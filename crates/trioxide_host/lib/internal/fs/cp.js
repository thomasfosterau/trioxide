// `fs.cp`, which copies files, links and whole directories.

import { checkBoolean, checkFunction, checkInteger, checkObject, codedError, describedError } from 'internal/errors';
import {
  checkPath,
  chmod,
  copyFile,
  lstat,
  mkdir,
  readdir,
  readlink,
  stat,
  symlink,
  unlink,
  utimes,
  waitFor,
} from 'internal/fs/operations';
import { provide } from 'internal/fs/optional';
import { dirname, isAbsolute, join, parse, resolve, sep } from 'path';

const DEFAULTS = {
  dereference: false,
  errorOnExist: false,
  filter: undefined,
  force: true,
  mode: 0,
  preserveTimestamps: false,
  recursive: false,
  verbatimSymlinks: false,
};

function checkOptions(options) {
  if (options === undefined) return DEFAULTS;
  checkObject(options, 'options');
  const own = { ...DEFAULTS, ...options };
  for (const [name, value] of Object.entries(DEFAULTS)) {
    if (typeof value === 'boolean') checkBoolean(own[name], `options.${name}`);
  }
  own.mode ??= 0;
  checkInteger(own.mode, 'mode', 0, 7);
  if (own.dereference && own.verbatimSymlinks) {
    throw codedError(
      TypeError,
      'ERR_INCOMPATIBLE_OPTION_PAIR',
      'Option "dereference" cannot be used in combination with option "verbatimSymlinks"',
    );
  }
  if (own.filter !== undefined) checkFunction(own.filter, 'options.filter');
  return own;
}

const NUMBERS = { EEXIST: 17, EINVAL: 22, EISDIR: 21, ENOTDIR: 20 };

const problem = (name, prefix, code, message, path) =>
  describedError(`ERR_FS_${name}`, prefix, {
    message,
    path,
    syscall: 'cp',
    errno: NUMBERS[code],
    code,
  });
const invalid = (message, path) => problem('CP_EINVAL', 'Invalid src or dest', 'EINVAL', message, path);
const existing = (path) =>
  problem('CP_EEXIST', 'Target already exists', 'EEXIST', `${path} already exists`, path);

const isSame = (one, other) => other.ino && other.dev && one.ino === other.ino && one.dev === other.dev;

function isWithin(outer, path) {
  const parts = (it) => resolve(it).split(sep).filter(Boolean);
  const own = parts(path);
  return parts(outer).every((part, i) => own[i] === part);
}

export function cp(from, to, options) {
  const checked = checkOptions(options);
  const [src, dest] = [checkPath(from, 'src'), checkPath(to, 'dest')].map(String);
  return copyFirst(src, dest, checked);
}

function* optional(operation) {
  try {
    return yield operation;
  } catch (error) {
    if (error.code === 'ENOENT') return undefined;
    throw error;
  }
}

function* copyFirst(src, dest, options) {
  if (!(yield* isWanted(src, dest, options))) return;
  const [source, target] = yield* checkPair(src, dest, options);
  yield* checkParents(src, source, dest);
  const parent = dirname(dest);
  if (!(yield* optional(stat(parent)))) yield mkdir(parent, { recursive: true });
  yield* copy(source, target, src, dest, options);
}

function* isWanted(src, dest, { filter }) {
  return !filter || (yield waitFor(filter(src, dest)));
}

function* checkPair(src, dest, { dereference }) {
  const look = dereference ? stat : lstat;
  const source = yield look(src, { bigint: true });
  const target = yield* optional(look(dest, { bigint: true }));
  if (target) {
    if (isSame(source, target)) throw invalid('src and dest cannot be the same', dest);
    if (source.isDirectory() && !target.isDirectory()) {
      throw problem(
        'CP_DIR_TO_NON_DIR',
        'Cannot overwrite non-directory with directory',
        'EISDIR',
        `cannot overwrite non-directory ${dest} with directory ${src}`,
        dest,
      );
    }
    if (!source.isDirectory() && target.isDirectory()) {
      throw problem(
        'CP_NON_DIR_TO_DIR',
        'Cannot overwrite directory with non-directory',
        'ENOTDIR',
        `cannot overwrite directory ${dest} with non-directory ${src}`,
        dest,
      );
    }
  }
  if (source.isDirectory() && isWithin(src, dest)) {
    throw invalid(`cannot copy ${src} to a subdirectory of self ${dest}`, dest);
  }
  return [source, target];
}

/** Whether it would copy a directory into itself, by way of a link. */
function* checkParents(src, source, dest) {
  const own = resolve(dirname(src));
  let parent = resolve(dirname(dest));
  while (parent !== own && parent !== parse(parent).root) {
    const stats = yield* optional(stat(parent, { bigint: true }));
    if (!stats) return;
    if (isSame(source, stats)) {
      throw invalid(`cannot copy ${src} to a subdirectory of self ${dest}`, dest);
    }
    parent = resolve(dirname(parent));
  }
}

function* copy(source, target, src, dest, options) {
  const mode = Number(source.mode);
  if (source.isDirectory()) {
    if (!options.recursive) {
      throw problem(
        'EISDIR',
        'Path is a directory',
        'EISDIR',
        `${src} is a directory (not copied)`,
        src,
      );
    }
    if (target && options.errorOnExist && !options.force) throw existing(dest);
    if (!target) yield mkdir(dest);
    for (const name of yield readdir(src)) yield* copyEntry(join(src, name), join(dest, name), options);
    if (!target) yield chmod(dest, mode);
  } else if (source.isFile() || source.isCharacterDevice() || source.isBlockDevice()) {
    if (target && !options.force) {
      if (options.errorOnExist) throw existing(dest);
      return;
    }
    if (target) yield unlink(dest);
    yield copyFile(src, dest, options.mode);
    if (options.preserveTimestamps) {
      if ((mode & 0o200) === 0) yield chmod(dest, mode | 0o200);
      const { atime, mtime } = yield stat(src);
      yield utimes(dest, atime, mtime);
    }
    yield chmod(dest, mode);
  } else if (source.isSymbolicLink()) yield* copyLink(target, src, dest, options);
  else if (source.isSocket()) {
    throw problem('CP_SOCKET', 'Cannot copy a socket file', 'EINVAL', `cannot copy a socket file: ${dest}`, dest);
  } else if (source.isFIFO()) {
    throw problem('CP_FIFO_PIPE', 'Cannot copy a FIFO pipe', 'EINVAL', `cannot copy a FIFO pipe: ${dest}`, dest);
  } else {
    throw problem(
      'CP_UNKNOWN',
      'Cannot copy an unknown file type',
      'EINVAL',
      `cannot copy an unknown file type: ${dest}`,
      dest,
    );
  }
}

function* copyEntry(src, dest, options) {
  if (!(yield* isWanted(src, dest, options))) return;
  const [source, target] = yield* checkPair(src, dest, options);
  yield* copy(source, target, src, dest, options);
}

function* copyLink(target, src, dest, { verbatimSymlinks }) {
  let from = yield readlink(src);
  if (!verbatimSymlinks && !isAbsolute(from)) from = resolve(dirname(src), from);
  if (target?.isSymbolicLink()) {
    let to = yield readlink(dest);
    if (!isAbsolute(to)) to = resolve(dirname(dest), to);
    if (isWithin(from, to)) throw invalid(`cannot copy ${from} to a subdirectory of self ${to}`, dest);
    if ((yield stat(src)).isDirectory() && isWithin(to, from)) {
      throw problem(
        'CP_SYMLINK_TO_SUBDIRECTORY',
        'Cannot overwrite symlink in subdirectory of self',
        'EINVAL',
        `cannot overwrite ${to} with ${from}`,
        dest,
      );
    }
    yield unlink(dest);
  }
  yield symlink(from, dest);
}

provide('cp', cp);
