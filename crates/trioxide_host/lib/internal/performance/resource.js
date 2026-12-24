// The entries of what `fetch` got (Resource Timing).

import { provide } from 'internal/optional';
import { INTERNAL, defineInterface, illegalConstructor, invalidThis } from 'internal/streams/common';
import { PerformanceEntry, buffer, bufferedCount, enqueue } from 'internal/performance/timeline';

const { setImmediate } = globalThis;

/** What a response's head counts for */
const HEAD_SIZE = 300;

export class PerformanceResourceTiming extends PerformanceEntry {
  /** The timing info of the Fetch Standard, with the entry's other properties */
  #info;

  constructor(token = undefined, name = undefined, info = undefined) {
    if (token !== INTERNAL) throw illegalConstructor();
    super(INTERNAL, name, 'resource', info.startTime, info.endTime - info.startTime);
    this.#info = info;
  }

  static #check(value) {
    if (Object(value) !== value || !(#info in value)) throw invalidThis('PerformanceResourceTiming');
    return value.#info;
  }

  // Node's has these three itself.
  get name() {
    PerformanceResourceTiming.#check(this);
    return super.name;
  }

  get startTime() {
    return PerformanceResourceTiming.#check(this).startTime;
  }

  get duration() {
    const { startTime, endTime } = PerformanceResourceTiming.#check(this);
    return endTime - startTime;
  }

  get initiatorType() {
    return PerformanceResourceTiming.#check(this).initiatorType;
  }

  get workerStart() {
    return PerformanceResourceTiming.#check(this).finalServiceWorkerStartTime;
  }

  get redirectStart() {
    return PerformanceResourceTiming.#check(this).redirectStartTime;
  }

  get redirectEnd() {
    return PerformanceResourceTiming.#check(this).redirectEndTime;
  }

  get fetchStart() {
    return PerformanceResourceTiming.#check(this).postRedirectStartTime;
  }

  get domainLookupStart() {
    return PerformanceResourceTiming.#check(this).finalConnectionTimingInfo?.domainLookupStartTime;
  }

  get domainLookupEnd() {
    return PerformanceResourceTiming.#check(this).finalConnectionTimingInfo?.domainLookupEndTime;
  }

  get connectStart() {
    return PerformanceResourceTiming.#check(this).finalConnectionTimingInfo?.connectionStartTime;
  }

  get connectEnd() {
    return PerformanceResourceTiming.#check(this).finalConnectionTimingInfo?.connectionEndTime;
  }

  get secureConnectionStart() {
    return PerformanceResourceTiming.#check(this).finalConnectionTimingInfo?.secureConnectionStartTime;
  }

  get nextHopProtocol() {
    return PerformanceResourceTiming.#check(this).finalConnectionTimingInfo?.ALPNNegotiatedProtocol;
  }

  get requestStart() {
    return PerformanceResourceTiming.#check(this).finalNetworkRequestStartTime;
  }

  get responseStart() {
    return PerformanceResourceTiming.#check(this).finalNetworkResponseStartTime;
  }

  get responseEnd() {
    return PerformanceResourceTiming.#check(this).endTime;
  }

  get encodedBodySize() {
    return PerformanceResourceTiming.#check(this).encodedBodySize;
  }

  get decodedBodySize() {
    return PerformanceResourceTiming.#check(this).decodedBodySize;
  }

  get transferSize() {
    const { cacheMode, encodedBodySize } = PerformanceResourceTiming.#check(this);
    return cacheMode === 'local' ? 0 : encodedBodySize + HEAD_SIZE;
  }

  get deliveryType() {
    return PerformanceResourceTiming.#check(this).deliveryType;
  }

  get responseStatus() {
    return PerformanceResourceTiming.#check(this).responseStatus;
  }

  toJSON() {
    PerformanceResourceTiming.#check(this);
    return Object.fromEntries(SHOWN.map((name) => [name, this[name]]));
  }
}
const OWN = [
  'initiatorType', 'nextHopProtocol', 'workerStart', 'redirectStart', 'redirectEnd', 'fetchStart',
  'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart',
  'responseStart', 'responseEnd', 'transferSize', 'encodedBodySize', 'decodedBodySize', 'deliveryType',
  'responseStatus',
];
const SHOWN = ['name', 'entryType', 'startTime', 'duration', ...OWN];
defineInterface(PerformanceResourceTiming, [...OWN, 'toJSON']);

let limit = 250;
/** The entries that there was no room for */
let waiting = [];
let isFull = false;
let tellFull;

export function setBufferSize(size) {
  limit = size;
}

/** Sets what tells the program that there's no room, so that it can make some. */
export function setTellFull(callback) {
  tellFull = callback;
}

function addWaiting() {
  while (waiting.length > 0) {
    const before = waiting.length;
    tellFull();
    const room = Math.max(limit - bufferedCount('resource'), 0);
    const kept = Math.min(room, waiting.length);
    for (let i = 0; i < kept; i++) buffer(waiting[i]);
    // Without any room the rest is lost.
    if (before <= waiting.length - kept) waiting = [];
    else waiting = waiting.slice(kept);
  }
  isFull = false;
}

export function markResourceTiming(
  info, url, initiatorType, global, cacheMode, bodyInfo, responseStatus, deliveryType = '',
) {
  const own = { __proto__: info, initiatorType, cacheMode, responseStatus, deliveryType };
  const entry = new PerformanceResourceTiming(INTERNAL, url, own);
  enqueue(entry);
  if (!isFull && bufferedCount('resource') < limit) {
    buffer(entry);
    return entry;
  }
  waiting.push(entry);
  if (!isFull) setImmediate(addWaiting);
  isFull = true;
  return entry;
}

provide('markResourceTiming', markResourceTiming);
