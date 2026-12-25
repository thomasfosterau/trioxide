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
export const DESCRIPTIONS = {
  __proto__: null,
  E2BIG: 'argument list too long',
  EACCES: 'permission denied',
  EADDRINUSE: 'address already in use',
  EADDRNOTAVAIL: 'address not available',
  EAFNOSUPPORT: 'address family not supported',
  EAGAIN: 'resource temporarily unavailable',
  EAI_ADDRFAMILY: 'address family not supported',
  EAI_AGAIN: 'temporary failure',
  EAI_BADFLAGS: 'bad ai_flags value',
  EAI_BADHINTS: 'invalid value for hints',
  EAI_CANCELED: 'request canceled',
  EAI_FAIL: 'permanent failure',
  EAI_FAMILY: 'ai_family not supported',
  EAI_MEMORY: 'out of memory',
  EAI_NODATA: 'no address',
  EAI_NONAME: 'unknown node or service',
  EAI_OVERFLOW: 'argument buffer overflow',
  EAI_PROTOCOL: 'resolved protocol is unknown',
  EAI_SERVICE: 'service not available for socket type',
  EAI_SOCKTYPE: 'socket type not supported',
  EALREADY: 'connection already in progress',
  EBADF: 'bad file descriptor',
  EBUSY: 'resource busy or locked',
  ECANCELED: 'operation canceled',
  ECHARSET: 'invalid Unicode character',
  ECONNABORTED: 'software caused connection abort',
  ECONNREFUSED: 'connection refused',
  ECONNRESET: 'connection reset by peer',
  EDESTADDRREQ: 'destination address required',
  EEXIST: 'file already exists',
  EFAULT: 'bad address in system call argument',
  EFBIG: 'file too large',
  EFTYPE: 'inappropriate file type or format',
  EHOSTDOWN: 'host is down',
  EHOSTUNREACH: 'host is unreachable',
  EILSEQ: 'illegal byte sequence',
  EINTR: 'interrupted system call',
  EINVAL: 'invalid argument',
  EIO: 'i/o error',
  EISCONN: 'socket is already connected',
  EISDIR: 'illegal operation on a directory',
  ELOOP: 'too many symbolic links encountered',
  EMFILE: 'too many open files',
  EMLINK: 'too many links',
  EMSGSIZE: 'message too long',
  ENAMETOOLONG: 'name too long',
  ENETDOWN: 'network is down',
  ENETUNREACH: 'network is unreachable',
  ENFILE: 'file table overflow',
  ENOBUFS: 'no buffer space available',
  ENODATA: 'no data available',
  ENODEV: 'no such device',
  ENOENT: 'no such file or directory',
  ENOEXEC: 'exec format error',
  ENOMEM: 'not enough memory',
  ENONET: 'machine is not on the network',
  ENOPROTOOPT: 'protocol not available',
  ENOSPC: 'no space left on device',
  ENOSYS: 'function not implemented',
  ENOTCONN: 'socket is not connected',
  ENOTDIR: 'not a directory',
  ENOTEMPTY: 'directory not empty',
  ENOTSOCK: 'socket operation on non-socket',
  ENOTSUP: 'operation not supported on socket',
  ENOTTY: 'inappropriate ioctl for device',
  ENXIO: 'no such device or address',
  EOF: 'end of file',
  EOVERFLOW: 'value too large for defined data type',
  EPERM: 'operation not permitted',
  EPIPE: 'broken pipe',
  EPROTO: 'protocol error',
  EPROTONOSUPPORT: 'protocol not supported',
  EPROTOTYPE: 'protocol wrong type for socket',
  ERANGE: 'result too large',
  EREMOTEIO: 'remote I/O error',
  EROFS: 'read-only file system',
  ESHUTDOWN: 'cannot send after transport endpoint shutdown',
  ESOCKTNOSUPPORT: 'socket type not supported',
  ESPIPE: 'invalid seek',
  ESRCH: 'no such process',
  ETIMEDOUT: 'connection timed out',
  ETXTBSY: 'text file is busy',
  EUNATCH: 'protocol driver not attached',
  EXDEV: 'cross-device link not permitted',
  UNKNOWN: 'unknown error',
};

export const describeSystemError = (code) => DESCRIPTIONS[code] ?? DESCRIPTIONS.UNKNOWN;

/** The error of a system call, given its code and number. */
export function systemError([code, errno], syscall, address, port) {
  let message = `${syscall} ${code}`;
  if (address === undefined) {
    const error = new Error(message);
    return Object.assign(error, { errno, code, syscall });
  }
  // These report only the code.
  if (!['bind', 'connect', 'send'].includes(syscall)) message += `: ${DESCRIPTIONS[code]}`;
  // Sockets with a path have no port, or -1 if a server fails.
  const isPath = port === undefined || port < 0;
  const error = new Error(`${message} ${address}${isPath ? '' : `:${port}`}`);
  Object.assign(error, { errno, code, syscall, address });
  if (port !== undefined) error.port = port;
  return error;
}

/** The error of an operation on a file, given what `native:fs` says went wrong. */
export function fileError([code, errno, syscall], path, dest) {
  let message = `${code}: ${DESCRIPTIONS[code]}, ${syscall}`;
  if (path !== undefined) message += ` '${path}'`;
  if (dest !== undefined) message += ` -> '${dest}'`;
  const error = Object.assign(new Error(message), { errno, code, syscall });
  if (path !== undefined) error.path = path;
  if (dest !== undefined) error.dest = dest;
  return error;
}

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
