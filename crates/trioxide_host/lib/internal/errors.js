// The errors of Node's modules: a built-in error with a `code`.

import {
  coded,
  describe_system_error,
  descriptions,
  file_error,
  invalid_argument_type,
  invalid_argument_value,
  not_in_range,
  received as received_value,
  system_error,
} from 'native:errors';

export const codedError = coded;
export const received = received_value;
export const invalidArgumentType = invalid_argument_type;
export const invalidArgumentValue = invalid_argument_value;
export const outOfRange = not_in_range;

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

export function checkArray(value, name) {
  if (!Array.isArray(value)) throw invalidArgumentType(name, 'an instance of Array', value);
}

export function checkBoolean(value, name) {
  if (typeof value !== 'boolean') throw invalidArgumentType(name, 'of type boolean', value);
}

export function checkNumber(value, name) {
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
}

export function checkInteger(value, name, least = Number.MIN_SAFE_INTEGER, most = Number.MAX_SAFE_INTEGER) {
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
  if (!Number.isInteger(value)) throw outOfRange(name, 'an integer', value);
  if (value < least || value > most) throw outOfRange(name, `>= ${least} && <= ${most}`, value);
}

/** The error of an operation that was aborted. */
export class AbortError extends Error {
  constructor(message = 'The operation was aborted', options = undefined) {
    super(message, options);
    this.code = 'ABORT_ERR';
    this.name = 'AbortError';
  }
}

/** What each of the system's errors is, in libuv's words. */
export const DESCRIPTIONS = descriptions();
export const describeSystemError = describe_system_error;
export const systemError = system_error;
export const fileError = file_error;

class SystemError extends Error {}
SystemError.prototype.name = 'SystemError';

/** An error that Node itself finds, described as if a system call had. */
export function describedError(code, prefix, info) {
  const { syscall, code: own, message, path, dest } = info;
  let text = `${prefix}: ${syscall} returned ${own} (${message})`;
  if (path !== undefined) text += ` ${path}`;
  if (dest !== undefined) text += ` => ${dest}`;
  const error = codedError(SystemError, code, text);
  Object.assign(error, { info, errno: info.errno, syscall });
  if (path !== undefined) error.path = path;
  if (dest !== undefined) error.dest = dest;
  return error;
}
