// node:fs

import { Buffer } from 'buffer';
import { checkFunction, checkObject } from 'internal/errors';
import { Dir } from 'internal/fs/dir';
import * as operations from 'internal/fs/operations';
import { provided, required } from 'internal/optional';
import { Dirent, Stats, constants } from 'internal/fs/stats';
import { exists as doesExist } from 'native:fs';

const { callbackForm, checkDescriptor, runCallback, runSync, syncForm } = operations;

const both = (name) => [
  callbackForm(name, operations[name]),
  syncForm(`${name}Sync`, operations[name]),
];

export const [access, accessSync] = both('access');
export const [appendFile, appendFileSync] = both('appendFile');
export const [chmod, chmodSync] = both('chmod');
export const [chown, chownSync] = both('chown');
export const [copyFile, copyFileSync] = both('copyFile');
export const [fchmod, fchmodSync] = both('fchmod');
export const [fchown, fchownSync] = both('fchown');
export const [fdatasync, fdatasyncSync] = both('fdatasync');
export const [fstat, fstatSync] = both('fstat');
export const [fsync, fsyncSync] = both('fsync');
export const [ftruncate, ftruncateSync] = both('ftruncate');
export const [futimes, futimesSync] = both('futimes');
export const [lchown, lchownSync] = both('lchown');
export const [link, linkSync] = both('link');
export const [lutimes, lutimesSync] = both('lutimes');
export const [mkdir, mkdirSync] = both('mkdir');
export const [mkdtemp, mkdtempSync] = both('mkdtemp');
export const [open, openSync] = both('open');
export const [opendir, opendirSync] = both('opendir');
export const [readFile, readFileSync] = both('readFile');
export const [readdir, readdirSync] = both('readdir');
export const [readlink, readlinkSync] = both('readlink');
export const [realpath, realpathSync] = both('realpath');
export const [rename, renameSync] = both('rename');
export const [rm, rmSync] = both('rm');
export const [rmdir, rmdirSync] = both('rmdir');
export const [statfs, statfsSync] = both('statfs');
export const [symlink, symlinkSync] = both('symlink');
export const [truncate, truncateSync] = both('truncate');
export const [unlink, unlinkSync] = both('unlink');
export const [utimes, utimesSync] = both('utimes');
export const [writeFile, writeFileSync] = both('writeFile');
export const [stat] = both('stat');
export const [lstat] = both('lstat');

[realpath.native, realpathSync.native] = both('nativeRealpath');

function statOrNothing(prepare, path, options, codes) {
  try {
    return runSync(prepare(path, options));
  } catch (error) {
    if (codes.includes(error.code) && options?.throwIfNoEntry === false) return undefined;
    throw error;
  }
}

export function statSync(path, options) {
  return statOrNothing(operations.stat, path, options, ['ENOENT', 'ENOTDIR']);
}

export function lstatSync(path, options) {
  return statOrNothing(operations.lstat, path, options, ['ENOENT']);
}

export function close(fd, callback = undefined) {
  const own = operations.close(fd);
  if (callback !== undefined) checkFunction(callback, 'cb');
  runCallback(own, (error) => {
    if (callback) callback(error);
    else if (error) throw error;
  });
}

export const closeSync = syncForm('closeSync', operations.close);

export function existsSync(path) {
  try {
    return doesExist(operations.checkPath(path));
  } catch {
    return false;
  }
}

export function exists(path, callback) {
  checkFunction(callback, 'cb');
  let own;
  try {
    own = operations.access(path);
  } catch {
    callback(false);
    return;
  }
  runCallback(own, (error) => callback(!error));
}

const promisified = Symbol.for('nodejs.util.promisify.custom');
Object.defineProperty(exists, promisified, {
  value: (path) => new Promise((resolve) => exists(path, resolve)),
});

// Reading and writing at a descriptor

/** Calls back with a count, and with what was read or written. */
function count(own, callback, value) {
  if (!own) {
    process.nextTick(callback, null, 0, value);
    return;
  }
  runCallback(own, (error, bytes) => callback(error, bytes || 0, value));
}

export function read(fd, ...rest) {
  checkDescriptor(fd);
  const callback = rest.pop();
  let [view, ...given] = rest;
  if (!ArrayBuffer.isView(view) && rest.length < 2) {
    if (view != null) checkObject(view, 'options');
    given = [view];
    view = view?.buffer ?? Buffer.alloc(16384);
  }
  operations.checkView(view);
  checkFunction(callback, 'cb');
  count(operations.readInto(fd, view, given), callback, view);
}

export function readSync(fd, view, ...given) {
  const own = operations.readInto(checkDescriptor(fd), view, given);
  return own ? runSync(own) : 0;
}

export function write(fd, data, ...given) {
  checkDescriptor(fd);
  const at = given.findIndex((it) => typeof it === 'function');
  if (at < 0) checkFunction(given.at(-1), 'cb');
  count(operations.writeFrom(fd, data, given.slice(0, at)), given[at], data);
}

export function writeSync(fd, data, ...given) {
  return runSync(operations.writeFrom(checkDescriptor(fd), data, given));
}

function vectors(name, prepare) {
  const own = {
    [name](fd, views, position, callback = position) {
      checkDescriptor(fd);
      operations.checkViews(views);
      checkFunction(callback, 'cb');
      const isEmpty = views.length === 0;
      count(isEmpty ? undefined : prepare(fd, views, operations.numeric(position)), callback, views);
    },
    [`${name}Sync`](fd, views, position) {
      checkDescriptor(fd);
      operations.checkViews(views);
      return views.length === 0 ? 0 : runSync(prepare(fd, views, operations.numeric(position)));
    },
  };
  return [own[name], own[`${name}Sync`]];
}

export const [readv, readvSync] = vectors('readv', operations.readv);
export const [writev, writevSync] = vectors('writev', operations.writev);

// Promises of these have both of what they call back with.
for (const [original, names] of [
  [read, ['bytesRead', 'buffer']],
  [readv, ['bytesRead', 'buffers']],
  [write, ['bytesWritten', 'buffer']],
  [writev, ['bytesWritten', 'buffer']],
]) {
  const value = (...args) =>
    new Promise((resolve, reject) => {
      original(...args, (error, bytes, data) => {
        if (error) reject(error);
        else resolve({ [names[0]]: bytes, [names[1]]: data });
      });
    });
  Object.defineProperty(original, promisified, { value });
}

// What only some programs have

const [copy, streams, promised] = ['cp', 'streams', 'promises'].map(provided);
export const { ReadStream, WriteStream } = streams ?? {};
export { ReadStream as FileReadStream, WriteStream as FileWriteStream, promised as promises };

const copyWithCallback = callbackForm('cp', (...args) => (copy ?? required('cp', '`fs.cp`'))(...args));

export function cp(...args) {
  const callback = args.at(-1);
  // It gets a result, though there is none.
  const done = (error) => (error ? callback(error) : callback(null, undefined));
  copyWithCallback(...args.slice(0, -1), typeof callback === 'function' ? done : callback);
}
export const cpSync = syncForm('cpSync', (...args) =>
  (copy ?? required('cp', '`fs.cpSync`'))(...args),
);

export function createReadStream(path, options) {
  const Class = ReadStream ?? required('streams', '`fs.createReadStream`');
  return new Class(path, options);
}

export function createWriteStream(path, options) {
  const Class = WriteStream ?? required('streams', '`fs.createWriteStream`');
  return new Class(path, options);
}

const later = (part, name) =>
  ({
    [name](...args) {
      return (provided(part) ?? required(part, `\`fs.${name}\``))[name](...args);
    },
  })[name];

const asBlob = provided('fs/blob');
export function openAsBlob(...args) {
  return (asBlob ?? required('fs/blob', '`fs.openAsBlob`'))(...args);
}

export const globSync = later('glob', 'globSync');
export const watch = later('watch', 'watch');
export const watchFile = later('watch', 'watchFile');
export const unwatchFile = later('watch', 'unwatchFile');

export function glob(pattern, options, callback = options) {
  checkFunction(callback, 'cb');
  const { glob: find } = provided('glob') ?? required('glob', '`fs.glob`');
  const collect = async () => {
    const found = [];
    for await (const own of find(pattern, options === callback ? undefined : options)) found.push(own);
    return found;
  };
  // Out of the promise, so that what the callback throws isn't a rejection.
  collect().then(
    (found) => process.nextTick(callback, null, found),
    (error) => process.nextTick(callback, error),
  );
}

export const { F_OK, R_OK, W_OK, X_OK } = constants;
export { Dir, Dirent, Stats, constants };
export { toUnixTimestamp as _toUnixTimestamp } from 'internal/fs/operations';

const fs = {
  appendFile,
  appendFileSync,
  access,
  accessSync,
  chown,
  chownSync,
  chmod,
  chmodSync,
  close,
  closeSync,
  copyFile,
  copyFileSync,
  cp,
  cpSync,
  createReadStream,
  createWriteStream,
  exists,
  existsSync,
  fchown,
  fchownSync,
  fchmod,
  fchmodSync,
  fdatasync,
  fdatasyncSync,
  fstat,
  fstatSync,
  fsync,
  fsyncSync,
  ftruncate,
  ftruncateSync,
  futimes,
  futimesSync,
  glob,
  globSync,
  lchown,
  lchownSync,
  lchmod: undefined,
  lchmodSync: undefined,
  link,
  linkSync,
  lstat,
  lstatSync,
  lutimes,
  lutimesSync,
  mkdir,
  mkdirSync,
  mkdtemp,
  mkdtempSync,
  open,
  openSync,
  readdir,
  readdirSync,
  read,
  readSync,
  readv,
  readvSync,
  readFile,
  readFileSync,
  readlink,
  readlinkSync,
  realpath,
  realpathSync,
  rename,
  renameSync,
  rm,
  rmSync,
  rmdir,
  rmdirSync,
  stat,
  statfs,
  statSync,
  statfsSync,
  symlink,
  symlinkSync,
  truncate,
  truncateSync,
  unwatchFile,
  unlink,
  unlinkSync,
  utimes,
  utimesSync,
  watch,
  watchFile,
  writeFile,
  writeFileSync,
  write,
  writeSync,
  writev,
  writevSync,
  Dirent,
  Stats,
  ReadStream,
  WriteStream,
  FileReadStream: ReadStream,
  FileWriteStream: WriteStream,
  _toUnixTimestamp: operations.toUnixTimestamp,
  Dir,
  openAsBlob,
  opendir,
  opendirSync,
  F_OK,
  R_OK,
  W_OK,
  X_OK,
  constants,
  promises: promised,
};
Object.defineProperty(fs, 'constants', { writable: false, configurable: false });
export default fs;
