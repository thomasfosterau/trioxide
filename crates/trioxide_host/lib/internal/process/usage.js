// What `process` says of the time and memory that the program takes.

import { checkNumber, checkObject, codedError, invalidArgumentValue } from 'internal/errors';
import { provide } from 'internal/optional';
import { heap, limits, resident, resources, thread_time } from 'native:usage';

function checkTime(previous, name) {
  const value = previous[name];
  if (typeof value === 'number' && value <= Number.MAX_SAFE_INTEGER && value >= 0) return;
  if (name === 'user') checkObject(previous, 'prevValue');
  checkNumber(value, `prevValue.${name}`);
  const { message } = invalidArgumentValue(`prevValue.${name}`, value);
  throw codedError(RangeError, 'ERR_INVALID_ARG_VALUE', message);
}

function timeSince([user, system], previous) {
  if (!previous) return { user, system };
  return { user: user - previous.user, system: system - previous.system };
}

function check(previous) {
  if (!previous) return;
  checkTime(previous, 'user');
  checkTime(previous, 'system');
}

function cpuUsage(prevValue) {
  check(prevValue);
  return timeSince(resources(), prevValue);
}

function threadCpuUsage(prevValue) {
  check(prevValue);
  return timeSince(thread_time(), prevValue);
}

/** The bytes in `ArrayBuffer`s are part of those in objects. */
function memoryUsage() {
  const [heapTotal, heapUsed] = heap();
  return { rss: resident(), heapTotal, heapUsed, external: 0, arrayBuffers: 0 };
}
memoryUsage.rss = () => resident();

const RESOURCES = [
  'userCPUTime', 'systemCPUTime', 'maxRSS', 'sharedMemorySize', 'unsharedDataSize', 'unsharedStackSize',
  'minorPageFault', 'majorPageFault', 'swappedOut', 'fsRead', 'fsWrite', 'ipcSent', 'ipcReceived',
  'signalsCount', 'voluntaryContextSwitches', 'involuntaryContextSwitches',
];
function resourceUsage() {
  const values = resources();
  return Object.fromEntries(RESOURCES.map((name, index) => [name, values[index]]));
}

function constrainedMemory() {
  const [limit] = limits();
  // What Node says when a group of processes has no limit.
  return limit === Infinity ? 2 ** 64 : limit;
}
const availableMemory = () => limits()[1];

provide('process/usage', (process) => {
  Object.assign(process, {
    availableMemory,
    constrainedMemory,
    cpuUsage,
    memoryUsage,
    resourceUsage,
    threadCpuUsage,
  });
});
