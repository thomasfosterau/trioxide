// `performance.nodeTiming` and `performance.eventLoopUtilization`.

import { custom } from 'internal/streams/common';
import { PerformanceEntry, show } from 'internal/performance/timeline';
import { loop_times, now } from 'native:performance';

/** Modules like this one are evaluated before the program's */
const bootstrapComplete = now();

const [START, EXIT, IDLE, TURNS, EVENTS, WAITING_EVENTS] = [0, 1, 2, 3, 4, 5];

/** The times when something was reached, whose names marks can't have */
const milestones = {
  __proto__: null,
  nodeStart: () => 0,
  v8Start: () => 0,
  environment: () => 0,
  loopStart: () => loop_times()[START],
  loopExit: () => loop_times()[EXIT],
  bootstrapComplete: () => bootstrapComplete,
};

export const isMilestone = (name) => name in milestones;
export const milestone = (name) => milestones[name]();

function uvMetricsInfo() {
  const times = loop_times();
  return { loopCount: times[TURNS], events: times[EVENTS], eventsWaiting: times[WAITING_EVENTS] };
}

class PerformanceNodeTiming {
  constructor() {
    const define = (name, value) => Object.defineProperty(this, name, { ...value, enumerable: true, configurable: true });
    define('name', { value: 'node' });
    define('entryType', { value: 'node' });
    define('startTime', { value: 0 });
    define('duration', { get: now });
    for (const name of Object.keys(milestones)) define(name, { get: milestones[name] });
    define('idleTime', { get: () => loop_times()[IDLE] });
    define('uvMetricsInfo', { get: uvMetricsInfo });
  }

  toJSON() {
    return {
      name: 'node',
      entryType: 'node',
      startTime: this.startTime,
      duration: this.duration,
      nodeStart: this.nodeStart,
      v8Start: this.v8Start,
      bootstrapComplete: this.bootstrapComplete,
      environment: this.environment,
      loopStart: this.loopStart,
      loopExit: this.loopExit,
      idleTime: this.idleTime,
    };
  }

  [custom](depth, options, inspect) {
    return show(this, 'PerformanceNodeTiming', () => this.toJSON(), depth, options, inspect);
  }
}
Object.setPrototypeOf(PerformanceNodeTiming.prototype, PerformanceEntry.prototype);

export const nodeTiming = new PerformanceNodeTiming();

const utilization = (idle, active) => ({ idle, active, utilization: active / (idle + active) });

/** How busy the event loop was: ever, since `earlier`, or between that and `later`. */
export function eventLoopUtilization(later, earlier) {
  const times = loop_times();
  if (times[START] <= 0) return { idle: 0, active: 0, utilization: 0 };
  if (earlier) return utilization(later.idle - earlier.idle, later.active - earlier.active);
  const idle = times[IDLE];
  const active = now() - times[START] - idle;
  return later ? utilization(idle - later.idle, active - later.active) : utilization(idle, active);
}
