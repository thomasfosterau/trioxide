// The errors of Node's modules: a built-in error with a `code`.

import { inspect } from 'native:util';

/** Makes an error with a code, which its stack shows after its name. */
export function codedError(Base, code, message) {
  const error = new Base(message);
  Object.defineProperty(error, 'stack', {
    value: error.stack.replace(error.name, `${error.name} [${code}]`),
    configurable: true,
    writable: true,
  });
  Object.defineProperty(error, 'toString', {
    value() {
      return `${this.name} [${code}]: ${this.message}`;
    },
    configurable: true,
    writable: true,
  });
  error.code = code;
  return error;
}

export function received(value) {
  if (value == null) return ` Received ${value}`;
  if (typeof value === 'function') return ` Received function ${value.name}`;
  if (typeof value === 'object') {
    if (value.constructor?.name) return ` Received an instance of ${value.constructor.name}`;
    return ` Received ${inspect(value, { depth: -1 })}`;
  }
  let shown = inspect(value);
  if (shown.length > 28) shown = `${shown.slice(0, 25)}...`;
  return ` Received type ${typeof value} (${shown})`;
}

function quoted(name) {
  if (name.endsWith(' argument')) return `The ${name}`;
  return `The "${name}" ${name.includes('.') ? 'property' : 'argument'}`;
}

/** `expected` completes "must be". */
export function invalidArgumentType(name, expected, value) {
  return codedError(TypeError, 'ERR_INVALID_ARG_TYPE', `${quoted(name)} must be ${expected}.${received(value)}`);
}

export function invalidArgumentValue(name, value, reason = 'is invalid') {
  let shown = inspect(value);
  if (shown.length > 128) shown = `${shown.slice(0, 128)}...`;
  const kind = name.includes('.') ? 'property' : 'argument';
  return codedError(TypeError, 'ERR_INVALID_ARG_VALUE', `The ${kind} '${name}' ${reason}. Received ${shown}`);
}

function withSeparators(value) {
  const text = String(value);
  if (!Number.isInteger(value) || Math.abs(value) <= 2 ** 32) return text;
  return text.replace(/\B(?=(\d{3})+$)/g, '_');
}

export function outOfRange(name, range, value) {
  const shown = typeof value === 'number' ? withSeparators(value) : inspect(value);
  return codedError(
    RangeError,
    'ERR_OUT_OF_RANGE',
    `The value of "${name}" is out of range. It must be ${range}. Received ${shown}`,
  );
}

export function checkFunction(value, name) {
  if (typeof value !== 'function') throw invalidArgumentType(name, 'of type function', value);
}

export function checkString(value, name) {
  if (typeof value !== 'string') throw invalidArgumentType(name, 'of type string', value);
}

export function checkObject(value, name) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw invalidArgumentType(name, 'of type object', value);
  }
}

/** The error of an operation that was aborted. */
export class AbortError extends Error {
  constructor(message = 'The operation was aborted', options = undefined) {
    super(message, options);
    this.code = 'ABORT_ERR';
    this.name = 'AbortError';
  }
}

const DESCRIPTIONS = {
  __proto__: null,
  EACCES: 'permission denied',
  EADDRINUSE: 'address already in use',
  EADDRNOTAVAIL: 'address not available',
  ECANCELED: 'operation canceled',
  ECONNABORTED: 'software caused connection abort',
  ECONNREFUSED: 'connection refused',
  ECONNRESET: 'connection reset by peer',
  EHOSTUNREACH: 'host is unreachable',
  EINVAL: 'invalid argument',
  ENETUNREACH: 'network is unreachable',
  ENOTCONN: 'socket is not connected',
  EPIPE: 'broken pipe',
  ETIMEDOUT: 'connection timed out',
  UNKNOWN: 'unknown error',
};

/** The error of a system call, given its code and number. */
export function systemError([code, errno], syscall, address, port) {
  let message = `${syscall} ${code}`;
  if (address === undefined) {
    const error = new Error(message);
    return Object.assign(error, { errno, code, syscall });
  }
  // Connecting reports only the code.
  if (syscall !== 'connect') message += `: ${DESCRIPTIONS[code]}`;
  const error = new Error(`${message} ${address}:${port}`);
  return Object.assign(error, { errno, code, syscall, address, port });
}
