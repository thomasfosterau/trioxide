// `util.debuglog`.

import { provide } from 'internal/optional';
import { format } from 'native:util';

let isListed;

/** Whether `NODE_DEBUG` lists a section. */
function isEnabled(section) {
  if (isListed === undefined) {
    const list = process.env.NODE_DEBUG;
    const pattern = list
      ?.replace(/[|\\{}()[\]^$+?.]/g, '\\$&')
      .replaceAll('*', '.*')
      .replaceAll(',', '$|^');
    const matcher = pattern ? new RegExp(`^${pattern}$`, 'i') : undefined;
    isListed = (name) => matcher !== undefined && matcher.test(name);
  }
  return isListed(section);
}

export function debuglog(section, ready) {
  const name = `${section}`.toUpperCase();
  let isReady = false;
  const write = (...values) => {
    process.stderr.write(`${name} ${process.pid}: ${format(...values)}\n`);
  };
  const log = (...values) => {
    if (!isReady) {
      isReady = true;
      const own = isEnabled(name) ? write : () => {};
      if (typeof ready === 'function') {
        Object.defineProperty(own, 'enabled', { get: () => isEnabled(name), configurable: true, enumerable: true });
        ready(own);
      }
    }
    if (isEnabled(name)) write(...values);
  };
  return Object.defineProperty(log, 'enabled', {
    get: () => isEnabled(name),
    configurable: true,
    enumerable: true,
  });
}

provide('debuglog', debuglog);
