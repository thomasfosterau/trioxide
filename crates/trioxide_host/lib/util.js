// node:util: what programs use most of it.

import { checkFunction, codedError, invalidArgumentType } from 'internal/errors';
import { format as nativeFormat, inspect as nativeInspect } from 'native:util';
import { setImmediate as waitImmediate, setTimeout as waitTimeout } from 'timers/promises';

export const format = nativeFormat;

export function inspect(value, options, depth) {
  // The older form: `showHidden` and `depth`.
  if (typeof options === 'boolean') return nativeInspect(value, { showHidden: options, depth });
  return nativeInspect(value, options);
}
inspect.custom = Symbol.for('nodejs.util.inspect.custom');

export function inherits(constructor, parent) {
  checkFunction(constructor, 'ctor');
  checkFunction(parent, 'superCtor');
  Object.defineProperty(constructor, 'super_', { value: parent, writable: true, configurable: true });
  Object.setPrototypeOf(constructor.prototype, parent.prototype);
}

const custom = Symbol.for('nodejs.util.promisify.custom');
for (const [timer, promised] of [
  [setTimeout, waitTimeout],
  [setImmediate, waitImmediate],
]) {
  Object.defineProperty(timer, custom, { value: promised, configurable: true });
}

export function promisify(original) {
  checkFunction(original, 'original');
  if (original[custom]) {
    checkFunction(original[custom], 'util.promisify.custom');
    return original[custom];
  }
  function promised(...args) {
    return new Promise((resolve, reject) => {
      original.call(this, ...args, (error, value) => (error ? reject(error) : resolve(value)));
    });
  }
  Object.setPrototypeOf(promised, Object.getPrototypeOf(original));
  Object.defineProperty(promised, custom, { value: promised, configurable: true });
  return Object.defineProperties(promised, Object.getOwnPropertyDescriptors(original));
}
promisify.custom = custom;

export function callbackify(original) {
  checkFunction(original, 'original');
  return function callbackified(...args) {
    const callback = args.pop();
    checkFunction(callback, 'last argument');
    original.apply(this, args).then(
      (value) => process.nextTick(callback, null, value),
      (reason) => {
        let error = reason;
        if (!reason) {
          error = codedError(
            Error,
            'ERR_FALSY_VALUE_REJECTION',
            'Promise was rejected with falsy value',
          );
          error.reason = reason;
        }
        process.nextTick(callback, error);
      },
    );
  };
}

export function deprecate(original, message, code) {
  let isWarned = false;
  function deprecated(...args) {
    if (!isWarned) {
      isWarned = true;
      const label = code ? `[${code}] ` : '';
      process.stderr.write(`(node:${process.pid}) ${label}DeprecationWarning: ${message}\n`);
    }
    return new.target
      ? Reflect.construct(original, args, new.target)
      : Reflect.apply(original, this, args);
  }
  Object.setPrototypeOf(deprecated, original);
  if (original.prototype) deprecated.prototype = original.prototype;
  return deprecated;
}

/** Rejects once a signal aborts. */
export async function aborted(signal) {
  if (signal === undefined) throw invalidArgumentType('signal', 'an instance of AbortSignal', signal);
  if (signal.aborted) return;
  await new Promise((resolve) => signal.addEventListener('abort', resolve, { once: true }));
}

const { TextDecoder, TextEncoder } = globalThis;
export { TextDecoder, TextEncoder };

const tag = (value) => Object.prototype.toString.call(value).slice(8, -1);
const typedArrayTag = Object.getOwnPropertyDescriptor(
  Object.getPrototypeOf(Uint8Array.prototype),
  Symbol.toStringTag,
).get;
const instance = (Class) => (value) => value instanceof Class;

export const types = {
  isArrayBuffer: instance(ArrayBuffer),
  isArrayBufferView: ArrayBuffer.isView,
  isAsyncFunction: (value) => typeof value === 'function' && tag(value).startsWith('Async'),
  isDataView: instance(DataView),
  isDate: instance(Date),
  isGeneratorFunction: (value) =>
    typeof value === 'function' && tag(value).endsWith('GeneratorFunction'),
  isGeneratorObject: (value) => tag(value) === 'Generator',
  isMap: instance(Map),
  isNativeError: instance(Error),
  isPromise: instance(Promise),
  isRegExp: instance(RegExp),
  isSet: instance(Set),
  isTypedArray: (value) => ArrayBuffer.isView(value) && typedArrayTag.call(value) !== undefined,
  isUint8Array: (value) => ArrayBuffer.isView(value) && typedArrayTag.call(value) === 'Uint8Array',
  isWeakMap: instance(WeakMap),
  isWeakSet: instance(WeakSet),
};

export function stripVTControlCharacters(text) {
  return text.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '');
}

export default {
  TextDecoder,
  TextEncoder,
  aborted,
  callbackify,
  deprecate,
  format,
  inherits,
  inspect,
  promisify,
  stripVTControlCharacters,
  types,
};
