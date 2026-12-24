// How an error that nothing caught in a worker gets to its parent: as one of the language's own
// classes, with all of its properties that can be cloned.

import { inspect } from 'native:util';
import { clone_message } from 'native:messaging';

const CLASSES = { __proto__: null, Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError };

function classOf(error) {
  for (let prototype = error; prototype !== null; prototype = Object.getPrototypeOf(prototype)) {
    const { name } = Object.getOwnPropertyDescriptor(prototype, 'constructor')?.value ?? {};
    if (typeof name === 'string' && CLASSES[name]?.prototype === prototype) return name;
  }
  return undefined;
}

function tryClone(value) {
  try {
    return clone_message(value)[0];
  } catch {
    return undefined;
  }
}

/** Its own properties, and those of its prototypes up to the language's. */
function propertiesOf(error) {
  const found = new Map();
  for (let object = error; object !== null && object !== Object.prototype; object = Object.getPrototypeOf(object)) {
    for (const key of Object.getOwnPropertyNames(object)) {
      if (found.has(key) || key === 'constructor') continue;
      const { get, enumerable } = Object.getOwnPropertyDescriptor(object, key);
      let value;
      try {
        value = get === undefined || object === error ? error[key] : get.call(error);
      } catch {
        continue;
      }
      if (typeof value === 'function' || typeof value === 'symbol') continue;
      const copy = key === 'cause' ? packError(value) : tryClone(value);
      if (copy !== undefined || value === undefined) found.set(key, [copy, enumerable]);
    }
  }
  return found;
}

export function packError(error) {
  const name = error !== null && typeof error === 'object' ? classOf(error) : undefined;
  if (name !== undefined) return { name, properties: propertiesOf(error) };
  try {
    return { value: clone_message(error)[0] };
  } catch {
    return { value: inspect(error) };
  }
}

export function unpackError(packed) {
  if (packed === undefined) return undefined;
  const { name, properties, value } = packed;
  if (name === undefined) return value;
  const error = new CLASSES[name]();
  for (const [key, [own, enumerable]] of properties) {
    const shown = key === 'cause' ? unpackError(own) : own;
    Object.defineProperty(error, key, { value: shown, enumerable, configurable: true, writable: true });
  }
  return error;
}
