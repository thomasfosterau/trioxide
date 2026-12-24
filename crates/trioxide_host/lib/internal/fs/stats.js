// What node:fs says about files: Stats and Dirent.

import { constants as readConstants, set_stats } from 'native:fs';

export const constants = Object.freeze(readConstants());

const TYPE = constants.S_IFMT;
const kinds = {
  isDirectory: [constants.S_IFDIR, constants.UV_DIRENT_DIR],
  isFile: [constants.S_IFREG, constants.UV_DIRENT_FILE],
  isBlockDevice: [constants.S_IFBLK, constants.UV_DIRENT_BLOCK],
  isCharacterDevice: [constants.S_IFCHR, constants.UV_DIRENT_CHAR],
  isSymbolicLink: [constants.S_IFLNK, constants.UV_DIRENT_LINK],
  isFIFO: [constants.S_IFIFO, constants.UV_DIRENT_FIFO],
  isSocket: [constants.S_IFSOCK, constants.UV_DIRENT_SOCKET],
};

class StatsBase {}

// `native:fs` makes these without calling their constructors.
export class Stats extends StatsBase {
  constructor(...values) {
    super();
    const names = ['dev', 'mode', 'nlink', 'uid', 'gid', 'rdev', 'blksize', 'ino', 'size', 'blocks'];
    names.push('atimeMs', 'mtimeMs', 'ctimeMs', 'birthtimeMs');
    names.forEach((name, i) => (this[name] = values[i]));
  }
}

class BigIntStats extends StatsBase {}

for (const [name, [type]] of Object.entries(kinds)) {
  const own = {
    [name]() {
      return (Number(this.mode) & TYPE) === type;
    },
  };
  StatsBase.prototype[name] = own[name];
}

// The dates are made when something asks for them.
for (const { prototype } of [Stats, BigIntStats]) {
  for (const name of ['atime', 'mtime', 'ctime', 'birthtime']) {
    Object.defineProperty(prototype, name, {
      get() {
        this[name] = new Date(Math.round(Number(this[`${name}Ms`])));
        return this[name];
      },
      set(value) {
        Object.defineProperty(this, name, { value, writable: true });
      },
      enumerable: true,
      configurable: true,
    });
  }
}

set_stats(Stats.prototype, BigIntStats.prototype);

const kType = Symbol('type');

export class Dirent {
  constructor(name, type, path) {
    this.name = name;
    this.parentPath = path;
    this.path = path;
    this[kType] = type;
  }
}

for (const [name, [, type]] of Object.entries(kinds)) {
  const own = {
    [name]() {
      return this[kType] === type;
    },
  };
  Object.defineProperty(Dirent.prototype, name, { value: own[name], writable: true, configurable: true });
}
