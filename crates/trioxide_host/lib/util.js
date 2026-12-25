// node:util: what programs use most of it.

import { checkBoolean, checkFunction, checkObject, codedError, invalidArgumentType } from 'internal/errors';
import { provided } from 'internal/optional';
import { deprecate } from 'internal/util/deprecate';
import { types } from 'internal/util/types';
import {
  format as nativeFormat,
  format_with_options as nativeFormatWithOptions,
  inspect as nativeInspect,
  set_defaults,
  set_inspect,
} from 'native:util';
import { setImmediate as waitImmediate, setTimeout as waitTimeout } from 'timers/promises';

export const format = nativeFormat;

export function formatWithOptions(options, ...values) {
  if (typeof options !== 'object' || options === null) {
    throw invalidArgumentType('inspectOptions', 'of type object', options);
  }
  return nativeFormatWithOptions(options, ...values);
}

export function inspect(value, options, depth, colors) {
  // The older form: `showHidden`, `depth` and `colors`.
  if (typeof options === 'boolean' || depth !== undefined || colors !== undefined) {
    const own = typeof options === 'boolean' ? { showHidden: options } : options;
    const older = Object.entries({ depth, colors }).filter(([, option]) => option !== undefined);
    return nativeInspect(value, { ...Object.fromEntries(older), ...own });
  }
  return nativeInspect(value, options);
}
inspect.custom = Symbol.for('nodejs.util.inspect.custom');
set_inspect(inspect);

let defaults;
Object.defineProperty(inspect, 'defaultOptions', {
  get() {
    if (!defaults) {
      defaults = Object.seal({
        showHidden: false,
        depth: 2,
        colors: false,
        customInspect: true,
        showProxy: false,
        maxArrayLength: 100,
        maxStringLength: 10000,
        breakLength: 80,
        compact: 3,
        sorted: false,
        getters: false,
        numericSeparator: false,
      });
      set_defaults(defaults);
    }
    return defaults;
  },
  set(options) {
    checkObject(options, 'options');
    Object.assign(inspect.defaultOptions, options);
  },
});

/** Errors of compiled programs don't say where SIGINT came. */
export function setTraceSigInt(enable) {
  checkBoolean(enable, 'enable');
}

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

/** Rejects once a signal aborts. */
export async function aborted(signal) {
  if (signal === undefined) throw invalidArgumentType('signal', 'an instance of AbortSignal', signal);
  if (signal.aborted) return;
  await new Promise((resolve) => signal.addEventListener('abort', resolve, { once: true }));
}

const { TextDecoder, TextEncoder } = globalThis;
export { TextDecoder, TextEncoder };

export function stripVTControlCharacters(text) {
  return text.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, '');
}

export const toUSVString = (text) => `${text}`.toWellFormed();

// These are only there if the program takes them from this module (`OPTIONAL_EXPORTS`), or if it
// names them.
export const {
  _extend,
  isArray,
  isBoolean,
  isBuffer,
  isDate,
  isError,
  isFunction,
  isNull,
  isNullOrUndefined,
  isNumber,
  isObject,
  isPrimitive,
  isRegExp,
  isString,
  isSymbol,
  isUndefined,
  log,
} = provided('legacy') ?? {};
export const { getSystemErrorMap, getSystemErrorMessage, getSystemErrorName } = provided('systemErrors') ?? {};
export const { MIMEParams, MIMEType } = provided('mime') ?? {};
const style = provided('style') ?? {};
export const { styleText } = style;
if (style.colors) Object.assign(inspect, { colors: style.colors, styles: style.styles });
export const debuglog = provided('debuglog');
export const diff = provided('diff');
export const isDeepStrictEqual = provided('isDeepStrictEqual');
export const parseArgs = provided('parseArgs');
export const parseEnv = provided('parseEnv');
export { debuglog as debug, deprecate, types };

export default {
  _extend,
  callbackify,
  debug: debuglog,
  debuglog,
  deprecate,
  format,
  styleText,
  formatWithOptions,
  getSystemErrorMap,
  getSystemErrorName,
  getSystemErrorMessage,
  inherits,
  inspect,
  isArray,
  isBoolean,
  isBuffer,
  isDeepStrictEqual,
  isNull,
  isNullOrUndefined,
  isNumber,
  isString,
  isSymbol,
  isUndefined,
  isRegExp,
  isObject,
  isDate,
  isError,
  isFunction,
  isPrimitive,
  log,
  promisify,
  setTraceSigInt,
  stripVTControlCharacters,
  toUSVString,
  aborted,
  types,
  parseEnv,
  parseArgs,
  TextDecoder,
  TextEncoder,
  MIMEType,
  MIMEParams,
  diff,
};
