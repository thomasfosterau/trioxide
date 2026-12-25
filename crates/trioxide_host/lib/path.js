// node:path: both kinds of paths, and those of the system as the module itself.

import { checkObject, checkString } from 'internal/errors';
import { provided, required } from 'internal/optional';

const isSlash = (code) => code === 47;
const isAnySlash = (code) => code === 47 || code === 92;

/** Resolves `.` and `..` and drops repeated separators. It has none at its start and end. */
function normalizeParts(path, isRelative, separator, isSeparator) {
  const parts = [];
  for (let start = 0, end = 0; end <= path.length; end++) {
    if (end < path.length && !isSeparator(path.charCodeAt(end))) continue;
    const part = path.slice(start, end);
    start = end + 1;
    if (part === '' || part === '.') continue;
    if (part !== '..') parts.push(part);
    else if (parts.length > 0 && parts.at(-1) !== '..') parts.pop();
    else if (isRelative) parts.push(part);
  }
  return parts.join(separator);
}

/** Where the last part of a path that begins at `start` is. Its end is -1 if there is none. */
function findBase(path, start, isSeparator) {
  let end = path.length;
  while (end > start && isSeparator(path.charCodeAt(end - 1))) end--;
  if (end === start) return [start, -1];
  let from = end - 1;
  while (from > start && !isSeparator(path.charCodeAt(from - 1))) from--;
  return [from, end];
}

/** Where the extension of a path's last part begins, or its end. */
function findExtension(base) {
  const dot = base.lastIndexOf('.');
  return dot <= 0 || base === '..' ? base.length : dot;
}

function baseOf(path, suffix, start, isSeparator) {
  const [from, end] = findBase(path, start, isSeparator);
  if (suffix === undefined || suffix === '' || suffix.length > path.length) {
    return end === -1 ? '' : path.slice(from, end);
  }
  if (suffix === path) return '';
  // Node doesn't cut off what is after a path that is the end of the suffix.
  if (end === -1) return path.slice(from);
  const base = path.slice(from, end);
  if (base.length < suffix.length && suffix.endsWith(base)) return path.slice(from);
  return base !== suffix && base.endsWith(suffix) ? base.slice(0, -suffix.length) : base;
}

function parseAfter(root, path, isSeparator) {
  const [from, end] = findBase(path, root.length, isSeparator);
  const base = end === -1 ? '' : path.slice(from, end);
  // As in Node, which counts from the root here.
  const dot = base === '..' && from === 1 && root === '/' && !isSeparator(92) ? 1 : findExtension(base);
  const dir = end !== -1 && from > root.length ? path.slice(0, from - 1) : root;
  return { root, dir, base, ext: base.slice(dot), name: base.slice(0, dot) };
}

function formatWith(separator, path) {
  checkObject(path, 'pathObject');
  const dir = path.dir || path.root;
  const extension = path.ext ? `${path.ext[0] === '.' ? '' : '.'}${path.ext}` : '';
  const base = path.base || `${path.name || ''}${extension}`;
  if (!dir) return base;
  return dir === path.root ? `${dir}${base}` : `${dir}${separator}${base}`;
}

const globs = (path, pattern, isWindows) =>
  (provided('path/globs') ?? required('path/globs', '`path.matchesGlob`'))(path, pattern, isWindows);

export const posix = {
  resolve(...paths) {
    let resolved = '';
    let isAbsolute = false;
    for (let index = paths.length - 1; index >= -1 && !isAbsolute; index--) {
      const path = index < 0 ? process.cwd() : paths[index];
      checkString(path, `paths[${index}]`);
      if (path === '') continue;
      resolved = `${path}/${resolved}`;
      isAbsolute = path[0] === '/';
    }
    resolved = normalizeParts(resolved, !isAbsolute, '/', isSlash);
    return isAbsolute ? `/${resolved}` : resolved || '.';
  },

  normalize(path) {
    checkString(path, 'path');
    if (path === '') return '.';
    const isAbsolute = path[0] === '/';
    let normal = normalizeParts(path, !isAbsolute, '/', isSlash);
    if (normal === '') {
      if (isAbsolute) return '/';
      normal = '.';
    }
    if (path.endsWith('/')) normal += '/';
    return isAbsolute ? `/${normal}` : normal;
  },

  isAbsolute(path) {
    checkString(path, 'path');
    return path[0] === '/';
  },

  join(...paths) {
    for (const path of paths) checkString(path, 'path');
    return posix.normalize(paths.filter((path) => path !== '').join('/'));
  },

  relative(from, to) {
    checkString(from, 'from');
    checkString(to, 'to');
    if (from === to) return '';
    const split = (path) => posix.resolve(path).split('/').filter((part) => part !== '');
    const own = split(from);
    const target = split(to);
    let common = 0;
    while (common < own.length && own[common] === target[common]) common++;
    return [...own.slice(common).fill('..'), ...target.slice(common)].join('/');
  },

  toNamespacedPath: (path) => path,

  dirname(path) {
    checkString(path, 'path');
    if (path === '') return '.';
    const isAbsolute = path[0] === '/';
    const [from, end] = findBase(path, 1, isSlash);
    if (end === -1 || from === 1) return isAbsolute ? '/' : '.';
    return from === 2 && isAbsolute ? '//' : path.slice(0, from - 1);
  },

  basename(path, suffix) {
    if (suffix !== undefined) checkString(suffix, 'suffix');
    checkString(path, 'path');
    return baseOf(path, suffix, 0, isSlash);
  },

  extname(path) {
    checkString(path, 'path');
    const base = baseOf(path, undefined, 0, isSlash);
    return base.slice(findExtension(base));
  },

  format: formatWith.bind(null, '/'),

  parse(path) {
    checkString(path, 'path');
    return parseAfter(path[0] === '/' ? '/' : '', path, isSlash);
  },

  matchesGlob(path, pattern) {
    return globs(path, pattern, false);
  },

  sep: '/',
  delimiter: ':',
  win32: null,
  posix: null,
};

/** `\\server\share`, or a path to a device as `\\.\pipe`. */
const SHARE = /^[\\/]{2}([^\\/]+)[\\/]+([^\\/]+)/;
const DRIVE = /^[a-z]:/i;
const RESERVED = /^(?:CON|PRN|AUX|NUL|(?:COM|LPT)[1-9\xb9\xb2\xb3])$/i;

/** The length of the root of a path, with the separator after it. */
function rootLength(path) {
  if (DRIVE.test(path)) return isAnySlash(path.charCodeAt(2)) ? 3 : 2;
  if (!isAnySlash(path.charCodeAt(0))) return 0;
  const length = SHARE.exec(path)?.[0].length ?? 0;
  return length < path.length ? length + 1 : length;
}

/** The device of a path, how much of the path is its root, and whether the path is absolute. */
function splitDevice(path) {
  if (DRIVE.test(path)) {
    const isAbsolute = isAnySlash(path.charCodeAt(2));
    return [path.slice(0, 2), isAbsolute ? 3 : 2, isAbsolute];
  }
  if (!isAnySlash(path.charCodeAt(0))) return ['', 0, false];
  if (!isAnySlash(path.charCodeAt(1))) return ['', 1, true];
  const share = SHARE.exec(path);
  if (!share) return ['', 0, true];
  const [root, server, name] = share;
  if (server === '.' || server === '?') return [`\\\\${server}`, 4, true];
  return [`\\\\${server}\\${name}`, root.length, true];
}

const isReserved = (path, colon) => RESERVED.test(path.slice(0, colon));

export const win32 = {
  resolve(...paths) {
    let device = '';
    let tail = '';
    let isAbsolute = false;
    for (let index = paths.length - 1; index >= -1; index--) {
      let path;
      if (index >= 0) {
        path = paths[index];
        checkString(path, `paths[${index}]`);
        if (path === '') continue;
      } else if (device === '') {
        path = process.cwd();
        if (paths.length === 0 || (paths.length === 1 && (paths[0] === '' || paths[0] === '.'))) {
          if (isAnySlash(path.charCodeAt(0))) return path.replaceAll('/', '\\');
        }
      } else {
        // Each drive has a current directory, which is in a variable of the environment.
        path = process.env[`=${device}`] || process.cwd();
        if (path.slice(0, 2).toLowerCase() !== device.toLowerCase() && path[2] === '\\') {
          path = `${device}\\`;
        }
      }
      const [own, rootEnd, isRooted] = splitDevice(path);
      if (own !== '') {
        if (device === '') device = own;
        else if (own.toLowerCase() !== device.toLowerCase()) continue;
      }
      if (!isAbsolute) {
        tail = `${path.slice(rootEnd)}\\${tail}`;
        isAbsolute = isRooted;
      }
      if (isAbsolute && device !== '') break;
    }
    tail = normalizeParts(tail, !isAbsolute, '\\', isAnySlash);
    return isAbsolute ? `${device}\\${tail}` : `${device}${tail}` || '.';
  },

  normalize(path) {
    checkString(path, 'path');
    if (path === '') return '.';
    if (path.length === 1) return path === '/' ? '\\' : path;
    const colon = path.indexOf(':');
    let [device, rootEnd, isAbsolute] = splitDevice(path);
    if (device === '\\\\.' || device === '\\\\?') {
      const name = path.slice(4, colon + 1);
      if (isReserved(name, name.length - 1)) {
        device = `\\\\?\\${name}`;
        rootEnd = 4 + name.length;
      }
    } else if (rootEnd === path.length && rootEnd > 2 && device.startsWith('\\\\')) {
      return `${device}\\`;
    } else if (device === '' && !isAbsolute && colon > 0 && isReserved(path, colon)) {
      device = path.slice(0, colon + 1);
      rootEnd = colon + 1;
    }
    let tail = normalizeParts(path.slice(rootEnd), !isAbsolute, '\\', isAnySlash);
    if (tail === '' && !isAbsolute) tail = '.';
    if (tail !== '' && isAnySlash(path.charCodeAt(path.length - 1))) tail += '\\';
    // What was in the middle of a path must not become a drive at its start.
    if (!isAbsolute && device === '' && colon !== -1) {
      if (DRIVE.test(tail) || /:(?:[\\/]|$)/.test(path)) return `.\\${tail}`;
    }
    if (isReserved(path, colon)) return `.\\${device}${tail}`;
    return isAbsolute ? `${device}\\${tail}` : `${device}${tail}`;
  },

  isAbsolute(path) {
    checkString(path, 'path');
    return /^(?:[a-z]:)?[\\/]/i.test(path);
  },

  join(...paths) {
    for (const path of paths) checkString(path, 'path');
    const [first = '.', ...rest] = paths.filter((path) => path !== '');
    let joined = [first, ...rest].join('\\');
    // Only a first path that is `\\server` itself begins a share.
    if (!/^[\\/]{2}[^\\/]/.test(first)) joined = joined.replace(/^[\\/]{2,}/, '\\');
    const hasReserved = joined.split('\\').some((part) => {
      const colon = part.indexOf(':');
      return colon !== -1 && isReserved(part, colon);
    });
    return hasReserved ? joined.replaceAll('/', '\\') : win32.normalize(joined);
  },

  relative(from, to) {
    checkString(from, 'from');
    checkString(to, 'to');
    if (from === to) return '';
    const own = win32.resolve(from);
    const target = win32.resolve(to);
    if (own.toLowerCase() === target.toLowerCase()) return '';
    const split = (path) => {
      const parts = path.replace(/^\\+|\\+$/g, '');
      return parts === '' ? [] : parts.split('\\');
    };
    const ownParts = split(own);
    const targetParts = split(target);
    let common = 0;
    while (
      common < ownParts.length &&
      common < targetParts.length &&
      ownParts[common].toLowerCase() === targetParts[common].toLowerCase()
    ) {
      common++;
    }
    if (common === 0 && ownParts.length > 0 && targetParts.length > 0) return target;
    return [...ownParts.slice(common).fill('..'), ...targetParts.slice(common)].join('\\');
  },

  toNamespacedPath(path) {
    if (typeof path !== 'string' || path === '') return path;
    const resolved = win32.resolve(path);
    if (resolved.length <= 2) return path;
    if (/^\\\\[^?.]/.test(resolved)) return `\\\\?\\UNC\\${resolved.slice(2)}`;
    return /^[a-z]:\\/i.test(resolved) ? `\\\\?\\${resolved}` : resolved;
  },

  dirname(path) {
    checkString(path, 'path');
    if (path === '') return '.';
    const root = rootLength(path);
    const [from, end] = findBase(path, root, isAnySlash);
    if (end !== -1 && from > root) return path.slice(0, from - 1);
    return root === 0 ? '.' : path.slice(0, root);
  },

  basename(path, suffix) {
    if (suffix !== undefined) checkString(suffix, 'suffix');
    checkString(path, 'path');
    return baseOf(path, suffix, DRIVE.test(path) ? 2 : 0, isAnySlash);
  },

  extname(path) {
    checkString(path, 'path');
    const base = baseOf(path, undefined, DRIVE.test(path) ? 2 : 0, isAnySlash);
    return base.slice(findExtension(base));
  },

  format: formatWith.bind(null, '\\'),

  parse(path) {
    checkString(path, 'path');
    return parseAfter(path.slice(0, rootLength(path)), path, isAnySlash);
  },

  matchesGlob(path, pattern) {
    return globs(path, pattern, true);
  },

  sep: '\\',
  delimiter: ';',
  win32: null,
  posix: null,
};

for (const own of [posix, win32]) {
  own.win32 = win32;
  own.posix = posix;
  own._makeLong = own.toNamespacedPath;
}

const system = process.platform === 'win32' ? win32 : posix;

export default system;
export const {
  _makeLong,
  basename,
  delimiter,
  dirname,
  extname,
  format,
  isAbsolute,
  join,
  matchesGlob,
  normalize,
  parse,
  relative,
  resolve,
  sep,
  toNamespacedPath,
} = system;
