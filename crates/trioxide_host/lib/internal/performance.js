// `performance` and the classes around it (High Resolution Time, Performance Timeline), with what
// Node adds to them.

import { checkFunction, checkObject, invalidArgumentType } from 'internal/errors';
import { provided } from 'internal/optional';
import { eventLoopUtilization, nodeTiming } from 'internal/performance/node_timing';
import {
  PerformanceResourceTiming, markResourceTiming, setBufferSize, setTellFull,
} from 'internal/performance/resource';
import {
  PerformanceEntry, PerformanceObserver, PerformanceObserverEntryList, bufferedEntries, clearBuffer, finish,
  missingArguments, show,
} from 'internal/performance/timeline';
import { PerformanceMark, PerformanceMeasure, clearMarkTimes, mark, measure } from 'internal/performance/user_timing';
import { INTERNAL, custom, defineGlobals, defineInterface, illegalConstructor, invalidThis } from 'internal/streams/common';
import { define_global } from 'native:global';
import { event_handler, set_event_handler } from 'native:messaging';
import { now, time_origin } from 'native:performance';

const timeOrigin = time_origin();

const optionalText = (value) => (value === undefined ? undefined : `${value}`);

class Performance extends EventTarget {
  #isPerformance = true;

  constructor() {
    if (arguments[0] !== INTERNAL) throw illegalConstructor();
    super();
  }

  static #check(value) {
    if (Object(value) !== value || !(#isPerformance in value)) throw invalidThis('Performance');
  }

  clearMarks(name = undefined) {
    Performance.#check(this);
    const own = optionalText(name);
    clearMarkTimes(own);
    clearBuffer('mark', own);
  }

  clearMeasures(name = undefined) {
    Performance.#check(this);
    clearBuffer('measure', optionalText(name));
  }

  clearResourceTimings(name = undefined) {
    Performance.#check(this);
    clearBuffer('resource', optionalText(name));
  }

  getEntries() {
    Performance.#check(this);
    return bufferedEntries();
  }

  getEntriesByName(name, type = undefined) {
    Performance.#check(this);
    if (arguments.length === 0) throw missingArguments('name');
    return bufferedEntries(`${name}`, optionalText(type));
  }

  getEntriesByType(type) {
    Performance.#check(this);
    if (arguments.length === 0) throw missingArguments('type');
    return bufferedEntries(undefined, `${type}`);
  }

  mark(name, options = {}) {
    Performance.#check(this);
    if (arguments.length === 0) throw missingArguments('name');
    return mark(name, options);
  }

  measure(name, startOrMeasureOptions = {}, endMark = undefined) {
    Performance.#check(this);
    if (arguments.length === 0) throw missingArguments('name');
    return measure(name, startOrMeasureOptions, endMark);
  }

  now() {
    Performance.#check(this);
    return now();
  }

  setResourceTimingBufferSize(maxSize) {
    Performance.#check(this);
    if (arguments.length === 0) throw missingArguments('maxSize');
    setBufferSize(maxSize >>> 0);
  }

  get timeOrigin() {
    Performance.#check(this);
    return timeOrigin;
  }

  toJSON() {
    Performance.#check(this);
    return {
      nodeTiming: this.nodeTiming,
      timeOrigin: this.timeOrigin,
      eventLoopUtilization: this.eventLoopUtilization(),
    };
  }

  [custom](depth, options, inspect) {
    const content = () => ({ nodeTiming: this.nodeTiming, timeOrigin: this.timeOrigin });
    return show(this, 'Performance', content, depth, options, inspect);
  }

  get onresourcetimingbufferfull() {
    return event_handler(this, 'resourcetimingbufferfull');
  }

  set onresourcetimingbufferfull(value) {
    set_event_handler(this, 'resourcetimingbufferfull', value);
  }
}
defineInterface(Performance, [
  'clearMarks', 'clearMeasures', 'clearResourceTimings', 'getEntries', 'getEntriesByName', 'getEntriesByType',
  'mark', 'measure', 'now', 'timeOrigin', 'toJSON', 'setResourceTimingBufferSize', 'onresourcetimingbufferfull',
]);

/** A function that does what another does, and makes an entry of how long it took. */
function timerify(fn, options = {}) {
  checkFunction(fn, 'fn');
  checkObject(options, 'options');
  const { histogram } = options;
  if (histogram !== undefined && !provided('isRecordable')?.(histogram)) {
    throw invalidArgumentType('options.histogram', 'an instance of RecordableHistogram', histogram);
  }
  const complete = (start, args) => {
    const entry = finish(fn.name, 'function', start, args);
    histogram?.record(Math.ceil(entry.duration * 1e6));
    args.forEach((argument, index) => {
      entry[index] = argument;
    });
  };
  function timerified(...args) {
    const start = now();
    if (new.target !== undefined) {
      const object = Reflect.construct(fn, args, fn);
      complete(start, args);
      return object;
    }
    const result = Reflect.apply(fn, this, args);
    if (typeof result?.finally === 'function') return result.finally(() => complete(start, args));
    complete(start, args);
    return result;
  }
  return Object.defineProperties(timerified, {
    length: { value: fn.length, enumerable: true, configurable: false },
    name: { value: `timerified ${fn.name}`, enumerable: true, configurable: false },
  });
}

for (const [name, value] of Object.entries({ eventLoopUtilization, nodeTiming, markResourceTiming, timerify })) {
  Object.defineProperty(Performance.prototype, name, { value, writable: true, enumerable: false, configurable: true });
}

const performance = new Performance(INTERNAL);
setTellFull(() => performance.dispatchEvent(new Event('resourcetimingbufferfull')));

export {
  Performance,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceObserver,
  PerformanceObserverEntryList,
  PerformanceResourceTiming,
  performance,
};
defineGlobals({
  Performance,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceObserver,
  PerformanceObserverEntryList,
  PerformanceResourceTiming,
});
define_global('performance', performance, true);
