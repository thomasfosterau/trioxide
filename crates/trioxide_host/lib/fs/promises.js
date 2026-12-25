// node:fs/promises

import { codedError } from 'internal/errors';
import { FileHandle, isIterable } from 'internal/fs/handle';
import * as operations from 'internal/fs/operations';
import { provide, provided, required } from 'internal/optional';
import { constants } from 'internal/fs/stats';

const { promiseForm } = operations;
const form = (name) => promiseForm(name, operations[name]);

export const access = form('access');
export const chmod = form('chmod');
export const chown = form('chown');
export const copyFile = form('copyFile');
export const lchown = form('lchown');
export const link = form('link');
export const lstat = form('lstat');
export const lutimes = form('lutimes');
export const mkdir = form('mkdir');
export const mkdtemp = form('mkdtemp');
export const opendir = form('opendir');
export const readdir = promiseForm('readdir', (path, options) => operations.readdir(path, options, 2));
export const readlink = form('readlink');
export const realpath = promiseForm('realpath', operations.nativeRealpath);
export const rename = form('rename');
export const rm = form('rm');
export const rmdir = form('rmdir');
export const stat = form('stat');
export const statfs = form('statfs');
export const symlink = form('symlink');
export const truncate = form('truncate');
export const unlink = form('unlink');
export const utimes = form('utimes');

export const cp = promiseForm('cp', (...args) =>
  (provided('cp') ?? required('cp', '`cp`'))(...args),
);

export async function* glob(pattern, options) {
  yield* (provided('glob') ?? required('glob', '`glob`')).glob(pattern, options);
}

export async function* watch(path, options) {
  yield* (provided('watch/promises') ?? required('watch/promises', '`watch`'))(path, options);
}

export async function lchmod() {
  throw codedError(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The lchmod() method is not implemented');
}

export async function open(path, flags, mode) {
  return new FileHandle(await operations.runPromise(operations.open(path, flags, mode)));
}

export async function readFile(path, options) {
  if (path instanceof FileHandle) return path.readFile(options);
  return operations.runPromise(operations.readFile(path, options));
}

export async function writeFile(path, data, options) {
  if (path instanceof FileHandle) return path.writeFile(data, options);
  if (!isIterable(data)) return operations.runPromise(operations.writeFile(path, data, options));
  const { flag, flush, mode, signal } = operations.checkOptions(options, { encoding: 'utf8' });
  if (signal?.aborted) throw operations.abortedBy(signal);
  const file = await open(path, flag || 'w', mode);
  try {
    await file.writeFile(data, options);
    if (flush) await file.sync();
  } finally {
    await file.close();
  }
  return undefined;
}

export async function appendFile(path, data, options) {
  const own = operations.checkOptions(options, { encoding: 'utf8' });
  return writeFile(path, data, { ...own, flag: own.flag || 'a' });
}

export { constants };

const promises = {
  access,
  copyFile,
  cp,
  glob,
  open,
  opendir,
  rename,
  truncate,
  rm,
  rmdir,
  mkdir,
  readdir,
  readlink,
  symlink,
  lstat,
  stat,
  statfs,
  link,
  unlink,
  chmod,
  lchmod,
  lchown,
  chown,
  utimes,
  lutimes,
  realpath,
  mkdtemp,
  writeFile,
  appendFile,
  readFile,
  watch,
  constants,
};
provide('promises', promises);
export default promises;
