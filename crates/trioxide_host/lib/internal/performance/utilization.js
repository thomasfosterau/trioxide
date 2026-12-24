// What `eventLoopUtilization` returns, for this thread or a worker.

const utilization = (idle, active) => ({ idle, active, utilization: active / (idle + active) });

/** From how long a loop was idle and active: ever, since `later`, or between `earlier` and that. */
export function utilizationOf(load, later, earlier) {
  if (load === undefined) return { idle: 0, active: 0, utilization: 0 };
  if (earlier) return utilization(later.idle - earlier.idle, later.active - earlier.active);
  const [idle, active] = load;
  return later ? utilization(idle - later.idle, active - later.active) : utilization(idle, active);
}
