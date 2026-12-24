// What node:fs does. Each function here checks its arguments and returns an operation, which can
// be done while the program waits, for a callback or for a promise.

import { Buffer } from 'buffer';
import {
  AbortError,
  checkBoolean,
  checkFunction,
  checkInteger,
  checkObject,
  codedError,
  describedError,
  fileError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import { isUrl, pathOf } from 'internal/file_url';
import { Dir } from 'internal/fs/dir';
import { Dirent, constants } from 'internal/fs/stats';
import {
  access as nativeAccess,
  chmod as nativeChmod,
  chown as nativeChown,
  close as nativeClose,
  copy_file as nativeCopyFile,
  fchmod as nativeFchmod,
  fchown as nativeFchown,
  fdatasync as nativeFdatasync,
  fstat as nativeFstat,
  fsync as nativeFsync,
  ftruncate as nativeFtruncate,
  futimes as nativeFutimes,
  link as nativeLink,
  lstat as nativeLstat,
  mkdir as nativeMkdir,
  mkdtemp as nativeMkdtemp,
  open as nativeOpen,
  opendir as nativeOpendir,
  read as nativeRead,
  read_file as nativeReadFile,
  read_vectors as nativeReadVectors,
  readlink as nativeReadlink,
  realpath as nativeResolve,
  rename as nativeRename,
  rm as nativeRm,
  rmdir as nativeRmdir,
  scandir as nativeScandir,
  stat as nativeStat,
  statfs as nativeStatfs,
  symlink as nativeSymlink,
  unlink as nativeUnlink,
  utimes as nativeUtimes,
  write as nativeWrite,
  write_file as nativeWriteFile,
  write_vectors as nativeWriteVectors,
} from 'native:fs';
import { join, resolve } from 'path';

const isWindows = process.platform === 'win32';
const MAX_INT32 = 2 ** 31 - 1;
const MAX_UINT32 = 2 ** 32 - 1;

// Doing operations

/**
 * An operation. `start` returns what comes of it, or calls the function it is given with that;
 * `path` and `dest` are for its error, and `finish` makes its value.
 *
 * An operation of several steps is a generator that yields them instead.
 */
const operation = (start, path, dest, finish) => ({ start, path, dest, finish });

const shown = (path) =>
  path instanceof Uint8Array ? Buffer.from(path.buffer, path.byteOffset, path.length).toString() : path;

// Those of descriptors, or of the several calls behind reading and writing a whole file.
const WITHOUT_PATH = new Set([
  'close',
  'fchmod',
  'fchown',
  'fdatasync',
  'fstat',
  'fsync',
  'ftruncate',
  'futime',
  'read',
  'write',
]);

function failure({ path, dest }, result) {
  if (WITHOUT_PATH.has(result[2])) return fileError(result);
  return fileError(result, result[3] ?? shown(path), shown(dest));
}

function complete(own, result) {
  // Nothing else that they return is an array.
  if (Array.isArray(result)) throw failure(own, result);
  return own.finish ? own.finish(result) : result;
}

export function runSync(own) {
  if (own.start) return complete(own, own.start());
  let step = own.next();
  while (!step.done) {
    let value;
    try {
      value = runSync(step.value);
    } catch (error) {
      step = own.throw(error);
      continue;
    }
    step = own.next(value);
  }
  return step.value;
}

function run(own) {
  return new Promise((done, fail) => {
    own.start((result) => {
      try {
        done(complete(own, result));
      } catch (error) {
        fail(error);
      }
    });
  });
}

async function runSteps(own) {
  let step = own.next();
  while (!step.done) {
    let value;
    try {
      value = await runPromise(step.value);
    } catch (error) {
      step = own.throw(error);
      continue;
    }
    step = own.next(value);
  }
  return step.value;
}

export const abortedBy = (signal) => new AbortError(undefined, { cause: signal.reason });

export function runPromise(own) {
  if (!own.start) return runSteps(own);
  const { signal } = own;
  if (!signal) return run(own);
  if (signal.aborted) return Promise.reject(abortedBy(signal));
  return new Promise((done, fail) => {
    const abort = () => fail(abortedBy(signal));
    signal.addEventListener('abort', abort, { once: true });
    run(own)
      .then(done, fail)
      .finally(() => signal.removeEventListener('abort', abort));
  });
}

export function runCallback(own, callback) {
  const succeed = (value) => (value === undefined ? callback(null) : callback(null, value));
  if (!own.start || own.signal) {
    // Out of the promise, so that what the callback throws isn't a rejection.
    runPromise(own).then(
      (value) => process.nextTick(succeed, value),
      (error) => process.nextTick(callback, error),
    );
    return;
  }
  own.start((result) => {
    let value;
    try {
      value = complete(own, result);
    } catch (error) {
      callback(error);
      return;
    }
    succeed(value);
  });
}

/** A step that is already done, or that a promise does. */
export const waitFor = (value) => ({
  start(done) {
    if (!done) return undefined;
    Promise.resolve(value).then(
      () => done(),
      () => done(),
    );
    return undefined;
  },
  finish: () => value,
});

// The three forms of a function

export function syncForm(name, prepare) {
  const own = {
    [name](...args) {
      return runSync(prepare(...args));
    },
  };
  return own[name];
}

export function callbackForm(name, prepare) {
  const own = {
    [name](...args) {
      const callback = args.length > 1 ? args.pop() : undefined;
      checkFunction(callback, 'cb');
      runCallback(prepare(...args), callback);
    },
  };
  return own[name];
}

export function promiseForm(name, prepare) {
  const own = {
    async [name](...args) {
      return runPromise(prepare(...args));
    },
  };
  return own[name];
}

// Checking arguments

export function checkPath(value, name = 'path') {
  const path = isUrl(value) ? pathOf(value) : value;
  if (typeof path === 'string') {
    if (!path.includes('\0')) return path;
  } else if (!(path instanceof Uint8Array)) {
    throw invalidArgumentType(name, 'of type string or an instance of Buffer or URL', path);
  } else if (!path.includes(0)) return path;
  throw invalidArgumentValue(name, path, 'must be a string, Uint8Array, or URL without null bytes');
}

export function checkOptions(options, otherwise = {}) {
  if (options == null || typeof options === 'function') return otherwise;
  let own = options;
  if (typeof options === 'string') own = { ...otherwise, encoding: options };
  else if (typeof options !== 'object') {
    throw invalidArgumentType('options', 'one of type string or object', options);
  }
  const { encoding, signal } = own;
  if (encoding && encoding !== 'buffer' && !Buffer.isEncoding(encoding)) {
    throw invalidArgumentValue('encoding', encoding, 'is invalid encoding');
  }
  if (signal !== undefined && (signal === null || typeof signal !== 'object' || !('aborted' in signal))) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
  return own;
}

export function checkDescriptor(value, name = 'fd') {
  checkInteger(value, name, 0, MAX_INT32);
  return value;
}

const isDescriptor = (value) => Number.isInteger(value) && value >= 0 && value <= MAX_INT32;

function checkMode(value, name = 'mode', otherwise = undefined) {
  let mode = value ?? otherwise;
  if (typeof mode === 'string') {
    if (!/^[0-7]+$/.test(mode)) {
      throw invalidArgumentValue(name, mode, 'must be a 32-bit unsigned integer or an octal string');
    }
    mode = Number.parseInt(mode, 8);
  }
  checkInteger(mode, name, 0, MAX_UINT32);
  return mode;
}

const { O_APPEND, O_CREAT, O_EXCL, O_RDONLY, O_RDWR, O_SYNC = 0, O_TRUNC, O_WRONLY } = constants;
const FLAGS = {
  __proto__: null,
  r: O_RDONLY,
  w: O_TRUNC | O_CREAT | O_WRONLY,
  a: O_APPEND | O_CREAT | O_WRONLY,
};

function checkFlags(flags, name = 'flags') {
  if (typeof flags === 'number') {
    checkInteger(flags, name, -(2 ** 31), MAX_INT32);
    return flags;
  }
  if (flags == null) return O_RDONLY;
  // A letter with `x`, `s` and `+`, of which the first two may also be before it.
  const [, before, letter, after, plus] = /^([sx]?)([rwa])([sx]?)(\+?)$/.exec(flags) ?? [];
  const extra = before || after;
  const allowed = { r: 's', w: 'x', a: 'sx' }[letter];
  if (!letter || (before && after) || !allowed.includes(extra)) {
    throw invalidArgumentValue(name, flags);
  }
  let own = FLAGS[letter];
  if (plus) own = (own & ~O_WRONLY) | O_RDWR;
  if (extra === 'x') own |= O_EXCL;
  if (extra === 's') own |= O_SYNC;
  return own;
}

function checkTime(value, name = 'time') {
  // eslint-disable-next-line eqeqeq
  if (typeof value === 'string' && +value == value) return +value;
  if (Number.isFinite(value)) return value < 0 ? Date.now() / 1000 : value;
  if (value instanceof Date) return value.getTime() / 1000;
  throw invalidArgumentType(name, 'an instance of Date or an Time in seconds', value);
}
export { checkTime as toUnixTimestamp };

const checkOwner = (value, name) => checkInteger(value, name, -1, MAX_UINT32);

export function checkView(value, name = 'buffer') {
  if (!ArrayBuffer.isView(value)) {
    throw invalidArgumentType(name, 'an instance of Buffer, TypedArray, or DataView', value);
  }
}

export function checkViews(value) {
  if (!Array.isArray(value) || !value.every(ArrayBuffer.isView)) {
    throw invalidArgumentType('buffers', 'an ArrayBufferView[]', value);
  }
}

/** The bytes to write that data is, given what to call it. */
export function checkData(data, encoding, name = 'data') {
  if (ArrayBuffer.isView(data)) return data;
  if (typeof data !== 'string') {
    const expected = 'of type string or an instance of Buffer, TypedArray, or DataView';
    throw invalidArgumentType(name, expected, data);
  }
  return Buffer.from(data, encoding || 'utf8');
}

// Files

export function open(path, flags, mode) {
  const own = checkPath(path);
  const [bits, permissions] = [checkFlags(flags), checkMode(mode, 'mode', 0o666)];
  return operation((done) => nativeOpen(own, bits, permissions, done), own);
}

export function close(fd) {
  checkDescriptor(fd);
  return operation((done) => nativeClose(fd, done));
}

const read = (fd, view, offset, length, position) =>
  operation((done) => nativeRead(fd, view, offset, length, position, done));
const write = (fd, view, offset, length, position) =>
  operation((done) => nativeWrite(fd, view, offset, length, position, done));
export const readv = (fd, views, position) =>
  operation((done) => nativeReadVectors(fd, views, position, done));
export const writev = (fd, views, position) =>
  operation((done) => nativeWriteVectors(fd, views, position, done));

/** Where to read or write: an offset, a length and a position that it was told, or in options. */
function placeOf(view, given) {
  const [first] = given;
  if (given.length > 1 || (first !== null && typeof first !== 'object')) return given;
  if (first != null) checkObject(first, 'options');
  const { offset = 0, length = view.byteLength - offset, position = null } = first ?? {};
  return [offset, length, position];
}

/** A position for `native:fs`, which reads on from the last one if there is none. */
function positionOf(position, length) {
  if (position == null) return undefined;
  if (typeof position === 'bigint') {
    const most = 2n ** 63n - 1n - BigInt(length);
    if (position < -1n || position > most) throw outOfRange('position', `>= -1 && <= ${most}`, position);
  } else if (typeof position === 'number') checkInteger(position, 'position', -1);
  else throw invalidArgumentType('position', 'of type bigint or integer', position);
  return position < 0 ? undefined : Number(position);
}

export const numeric = (position) => (typeof position === 'number' ? position : undefined);

/** Reads into a view, unless there is nothing to read. */
export function readInto(fd, view, given) {
  checkView(view);
  const [offset = 0, long, position] = placeOf(view, given);
  if (offset !== null) checkInteger(offset, 'offset', 0);
  const length = long === undefined && given.length < 2 ? view.byteLength - offset : long | 0;
  if (length === 0) return undefined;
  if (view.byteLength === 0) throw invalidArgumentValue('buffer', view, 'is empty and cannot be written');
  if (length < 0) throw outOfRange('length', '>= 0', length);
  if (offset + length > view.byteLength) {
    throw outOfRange('length', `<= ${view.byteLength - offset}`, length);
  }
  return read(fd, view, offset ?? 0, length, positionOf(position, length));
}

/** Writes a view, or a string with a position and an encoding. */
export function writeFrom(fd, data, given) {
  if (!ArrayBuffer.isView(data)) {
    const [position, encoding] = given;
    const bytes = checkData(data, encoding, 'buffer');
    if (encoding === 'hex' && data.length % 2 !== 0) {
      throw invalidArgumentValue('encoding', encoding, `is invalid for data of length ${data.length}`);
    }
    return write(fd, bytes, 0, bytes.length, numeric(position));
  }
  const [offset, long, position] = placeOf(data, given);
  if (offset != null) checkInteger(offset, 'offset', 0);
  const from = offset ?? 0;
  const length = typeof long === 'number' ? long : data.byteLength - from;
  if (from > data.byteLength) throw outOfRange('offset', `<= ${data.byteLength}`, from);
  if (length > data.byteLength - from) {
    throw outOfRange('length', `<= ${data.byteLength - from}`, length);
  }
  if (length < 0) throw outOfRange('length', '>= 0', length);
  return write(fd, data, from, length, numeric(position));
}

export function readFile(path, options) {
  const { encoding, flag, signal } = checkOptions(options, { flag: 'r' });
  if (encoding === 'buffer') {
    throw codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
  }
  const own = isDescriptor(path) ? path : checkPath(path);
  const flags = checkFlags(flag ?? 'r', 'options.flag');
  const start = (done) => nativeReadFile(own, flags, encoding || undefined, done);
  return { ...operation(start, own), signal };
}

export function writeFile(path, data, options) {
  const { encoding, flag, flush, mode, signal } = checkOptions(options, {
    encoding: 'utf8',
    flag: 'w',
  });
  if (flush != null) checkBoolean(flush, 'options.flush');
  const bytes = checkData(data, encoding);
  const own = isDescriptor(path) ? path : checkPath(path);
  const [flags, permissions] = [checkFlags(flag || 'w'), checkMode(mode, 'mode', 0o666)];
  const start = (done) => nativeWriteFile(own, bytes, flags, permissions, flush, done);
  return { ...operation(start, own), signal };
}

export function appendFile(path, data, options) {
  const own = checkOptions(options, { encoding: 'utf8' });
  return writeFile(path, data, { ...own, flag: isDescriptor(path) ? 'a' : own.flag || 'a' });
}

export function ftruncate(fd, length = 0) {
  checkDescriptor(fd);
  checkInteger(length, 'len');
  return operation((done) => nativeFtruncate(fd, Math.max(0, length), done));
}

export function truncate(path, length = 0) {
  if (typeof path === 'number') return ftruncate(path, length);
  checkInteger(length, 'len');
  return truncating(open(path, 'r+'), length);
}

function* truncating(opening, length) {
  const fd = yield opening;
  try {
    yield ftruncate(fd, length);
  } finally {
    yield close(fd);
  }
}

export function fsync(fd) {
  checkDescriptor(fd);
  return operation((done) => nativeFsync(fd, done));
}

export function fdatasync(fd) {
  checkDescriptor(fd);
  return operation((done) => nativeFdatasync(fd, done));
}

export function copyFile(from, to, mode) {
  const [src, dest] = [checkPath(from, 'src'), checkPath(to, 'dest')];
  checkBits(mode);
  return operation((done) => nativeCopyFile(src, dest, mode ?? 0, done), src, dest);
}

function checkBits(mode) {
  if (mode == null) return;
  if (!Number.isInteger(mode)) {
    throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'mode must be int32 or null/undefined');
  }
  if (mode < 0 || mode > 7) {
    throw codedError(RangeError, 'ERR_OUT_OF_RANGE', 'mode is out of range: >= 0 && <= 7');
  }
}

// What the system knows about files

export function access(path, mode) {
  const own = checkPath(path);
  checkBits(mode);
  return operation((done) => nativeAccess(own, mode ?? 0, done), own);
}

export function stat(path, options) {
  const own = checkPath(path);
  return operation((done) => nativeStat(own, options?.bigint, done), own);
}

export function lstat(path, options) {
  const own = checkPath(path);
  return operation((done) => nativeLstat(own, options?.bigint, done), own);
}

export function fstat(fd, options) {
  checkDescriptor(fd);
  return operation((done) => nativeFstat(fd, options?.bigint, done));
}

class StatFs {
  constructor(numbers) {
    Object.assign(this, numbers);
  }
}

export function statfs(path, options) {
  const own = checkPath(path);
  const start = (done) => nativeStatfs(own, options?.bigint, done);
  return operation(start, own, undefined, (numbers) => new StatFs(numbers));
}

export function chmod(path, mode) {
  const [own, permissions] = [checkPath(path), checkMode(mode)];
  return operation((done) => nativeChmod(own, permissions, done), own);
}

export function fchmod(fd, mode) {
  checkDescriptor(fd);
  const permissions = checkMode(mode);
  return operation((done) => nativeFchmod(fd, permissions, done));
}

const changeOwner = (isFollowed) => (path, user, group) => {
  const own = checkPath(path);
  checkOwner(user, 'uid');
  checkOwner(group, 'gid');
  return operation((done) => nativeChown(own, user, group, isFollowed, done), own);
};
export const chown = changeOwner(true);
export const lchown = changeOwner(false);

export function fchown(fd, user, group) {
  checkDescriptor(fd);
  checkOwner(user, 'uid');
  checkOwner(group, 'gid');
  return operation((done) => nativeFchown(fd, user, group, done));
}

const changeTimes = (isFollowed) => (path, atime, mtime) => {
  const own = checkPath(path);
  const times = [checkTime(atime), checkTime(mtime)];
  return operation((done) => nativeUtimes(own, ...times, isFollowed, done), own);
};
export const utimes = changeTimes(true);
export const lutimes = changeTimes(false);

export function futimes(fd, atime, mtime) {
  checkDescriptor(fd);
  const times = [checkTime(atime, 'atime'), checkTime(mtime, 'mtime')];
  return operation((done) => nativeFutimes(fd, ...times, done));
}

// Names

export function rename(from, to) {
  const [path, dest] = [checkPath(from, 'oldPath'), checkPath(to, 'newPath')];
  return operation((done) => nativeRename(path, dest, done), path, dest);
}

export function link(existing, added) {
  const [path, dest] = [checkPath(existing, 'existingPath'), checkPath(added, 'newPath')];
  return operation((done) => nativeLink(path, dest, done), path, dest);
}

export function symlink(target, path, type) {
  const own = typeof type === 'string' ? type : undefined;
  if (own && !['dir', 'file', 'junction'].includes(own)) {
    throw codedError(
      Error,
      'ERR_FS_INVALID_SYMLINK_TYPE',
      `Symlink type must be one of "dir", "file", or "junction". Received "${own}"`,
    );
  }
  const [to, dest] = [checkPath(target, 'target'), checkPath(path)];
  const make = (isDirectory) =>
    operation((done) => nativeSymlink(to, dest, isDirectory, done), to, dest);
  if (own || !isWindows) return make(own !== 'file');
  return linking(make, resolve(shown(dest), '..', shown(to)));
}

/** Windows has two kinds of links. */
function* linking(make, target) {
  let isDirectory = false;
  try {
    isDirectory = (yield stat(target)).isDirectory();
  } catch {
    // It may lead nowhere.
  }
  return yield make(isDirectory);
}

export function readlink(path, options) {
  const { encoding } = checkOptions(options);
  const own = checkPath(path);
  return operation((done) => nativeReadlink(own, encoding, done), own);
}

export function unlink(path) {
  const own = checkPath(path);
  return operation((done) => nativeUnlink(own, done), own);
}

export function nativeRealpath(path, options) {
  const { encoding } = checkOptions(options);
  const own = checkPath(path);
  return operation((done) => nativeResolve(own, encoding, done), own);
}

export function realpath(path, options) {
  checkOptions(options);
  return resolving(resolve(shown(checkPath(path))), options);
}

function* resolving(path, options) {
  try {
    return yield nativeRealpath(path, options);
  } catch (error) {
    // Node resolves one name after the other, and says which it couldn't.
    const names = path.split(isWindows ? /[\\/]/ : '/');
    let current = `${names.shift()}/`;
    for (const name of names) {
      const next = join(current, name);
      const isLink = (yield lstat(next)).isSymbolicLink();
      if (isLink) yield stat(next);
      current = isLink ? yield nativeRealpath(next) : next;
    }
    throw error;
  }
}

// Directories

export function mkdir(path, options) {
  const isMode = typeof options === 'number' || typeof options === 'string';
  const { mode, recursive } = isMode ? { mode: options } : (options ?? {});
  if (recursive !== undefined) checkBoolean(recursive, 'options.recursive');
  const permissions = checkMode(mode, isMode ? 'mode' : 'options.mode', 0o777);
  const own = checkPath(path);
  return operation((done) => nativeMkdir(own, permissions, recursive, done), own);
}

export function mkdtemp(prefix, options) {
  const { encoding } = checkOptions(options);
  const own = checkPath(prefix, 'prefix');
  return operation((done) => nativeMkdtemp(own, encoding, done), `${shown(own)}XXXXXX`);
}

/** `order` is 1 or 2 for what callbacks and promises get when it goes through all below. */
export function readdir(path, options, order = 1) {
  const { encoding, recursive, withFileTypes } = checkOptions(options);
  if (recursive != null) checkBoolean(recursive, 'options.recursive');
  const own = checkPath(path);
  const isTyped = Boolean(withFileTypes);
  const start = (done) => nativeScandir(own, encoding, isTyped, recursive ? order : 0, done);
  return operation(start, own, undefined, ({ names, kinds, parents }) => {
    if (!isTyped) return names;
    const parent = (i) => (parents[i] ? join(shown(own), parents[i]) : own);
    return names.map((name, i) => new Dirent(name, kinds[i], parent(i)));
  });
}

export function opendir(path, options) {
  const own = checkPath(path);
  const checked = { bufferSize: 32, ...checkOptions(options) };
  checkInteger(checked.bufferSize, 'options.bufferSize', 1, MAX_UINT32);
  const entriesOf = (at) => operation((done) => nativeOpendir(at, done), at);
  return operation(entriesOf(own).start, own, undefined, (read) => {
    return new Dir(own, read, checked, { entriesOf, operation, runCallback, runPromise, runSync });
  });
}

function checkRemoval(options, otherwise) {
  if (options === undefined) return otherwise;
  checkObject(options, 'options');
  const own = { ...otherwise, ...options };
  if (own.recursive !== undefined) checkBoolean(own.recursive, 'options.recursive');
  if (own.force !== undefined) checkBoolean(own.force, 'options.force');
  checkInteger(own.retryDelay, 'options.retryDelay', 0, MAX_INT32);
  checkInteger(own.maxRetries, 'options.maxRetries', 0, MAX_UINT32);
  return own;
}

const RETRYING = { retryDelay: 100, maxRetries: 0 };

export function rm(path, options) {
  const own = checkPath(path);
  return removing(own, checkRemoval(options, RETRYING));
}

function* removing(path, { force, maxRetries, recursive, retryDelay }) {
  let stats;
  try {
    stats = yield lstat(path);
  } catch (error) {
    if (force && error.code === 'ENOENT') return;
    throw error;
  }
  if (stats.isDirectory() && !recursive) {
    throw describedError('ERR_FS_EISDIR', 'Path is a directory', {
      code: 'EISDIR',
      message: 'is a directory',
      path,
      syscall: 'rm',
      errno: 21,
    });
  }
  yield operation((done) => nativeRm(path, maxRetries, retryDelay, done), path);
}

export function rmdir(path, options) {
  const own = checkPath(path);
  const checked = checkRemoval(options, RETRYING);
  const only = operation((done) => nativeRmdir(own, done), own);
  return checked.recursive ? removingDirectory(own, checked, only) : only;
}

function* removingDirectory(path, options, only) {
  if ((yield lstat(path)).isDirectory()) yield* removing(path, options);
  else yield only;
}
