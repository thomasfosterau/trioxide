// Marks and measures (User Timing).

import { checkObject, checkString, codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { INTERNAL, defineInterface, illegalConstructor, invalidThis } from 'internal/streams/common';
import { isMilestone, milestone } from 'internal/performance/node_timing';
import { PerformanceEntry, buffer, enqueue, missingArguments } from 'internal/performance/timeline';
import { now } from 'native:performance';

const { structuredClone } = globalThis;

/** The time of the latest mark with each name */
const times = new Map();

function invalidTimestamp(time) {
  return codedError(TypeError, 'ERR_PERFORMANCE_INVALID_TIMESTAMP', `${time} is not a valid timestamp`);
}

function invalidOptions(message) {
  return codedError(TypeError, 'ERR_PERFORMANCE_MEASURE_INVALID_OPTIONS', message);
}

const copyDetail = (options) => (options?.detail == null ? null : structuredClone(options.detail));

/** The time that a mark's name, or a number, stands for. */
function timeOf(mark) {
  if (mark === undefined) return undefined;
  if (typeof mark === 'number') {
    if (mark < 0) throw invalidTimestamp(mark);
    return mark;
  }
  const name = `${mark}`;
  if (isMilestone(name)) return milestone(name);
  const time = times.get(name);
  if (time === undefined) {
    throw new DOMException(`The "${name}" performance mark has not been set`, 'SyntaxError');
  }
  return time;
}

export class PerformanceMark extends PerformanceEntry {
  #detail;

  constructor(name, options = undefined) {
    if (arguments.length === 0) throw missingArguments('name');
    const text = `${name}`;
    if (isMilestone(text)) throw invalidArgumentValue('name', text);
    if (options != null) checkObject(options, 'options');
    const startTime = options?.startTime ?? now();
    if (typeof startTime !== 'number') throw invalidArgumentType('startTime', 'of type number', startTime);
    if (startTime < 0) throw invalidTimestamp(startTime);
    times.set(text, startTime);
    const detail = copyDetail(options);
    super(INTERNAL, text, 'mark', startTime, 0);
    this.#detail = detail;
  }

  get detail() {
    if (Object(this) !== this || !(#detail in this)) throw invalidThis('PerformanceMark');
    return this.#detail;
  }

  toJSON() {
    return { ...super.toJSON(), detail: this.#detail };
  }
}
defineInterface(PerformanceMark, ['detail']);

export class PerformanceMeasure extends PerformanceEntry {
  #detail;

  constructor(token = undefined, name = undefined, startTime = undefined, duration = undefined, detail = undefined) {
    if (token !== INTERNAL) throw illegalConstructor();
    super(INTERNAL, name, 'measure', startTime, duration);
    this.#detail = detail;
  }

  get detail() {
    if (Object(this) !== this || !(#detail in this)) throw invalidThis('PerformanceMeasure');
    return this.#detail;
  }

  toJSON() {
    return { ...super.toJSON(), detail: this.#detail };
  }
}
defineInterface(PerformanceMeasure, ['detail']);

function add(entry) {
  enqueue(entry);
  buffer(entry);
  return entry;
}

export const mark = (name, options) => add(new PerformanceMark(name, options));

/** When a measure starts and ends. */
function span(startOrOptions, endMark) {
  const options = startOrOptions !== null && typeof startOrOptions === 'object' ? startOrOptions : {};
  const { start, end, duration } = options;
  const hasTimes = start !== undefined || end !== undefined;
  if (hasTimes) {
    if (endMark !== undefined) throw invalidOptions('endMark must not be specified');
    if (start !== undefined && end !== undefined && duration !== undefined) {
      throw invalidOptions('Must not have options.start, options.end, and options.duration specified');
    }
  }
  let to;
  if (endMark !== undefined) to = timeOf(endMark);
  else if (end !== undefined) to = timeOf(end);
  else if (hasTimes && duration !== undefined) to = timeOf(start) + timeOf(duration);
  else to = now();
  let from = 0;
  if (typeof startOrOptions === 'string') from = timeOf(startOrOptions);
  else if (start !== undefined) from = timeOf(start);
  else if (hasTimes && duration !== undefined) from = to - timeOf(duration);
  return [from, to];
}

export function measure(name, startOrOptions, endMark) {
  checkString(name, 'name');
  const [from, to] = span(startOrOptions, endMark);
  return add(new PerformanceMeasure(INTERNAL, name, from, to - from, copyDetail(startOrOptions)));
}

export function clearMarkTimes(name) {
  if (name === undefined) {
    times.clear();
    return;
  }
  if (isMilestone(name)) throw invalidArgumentValue('name', name);
  times.delete(name);
}
