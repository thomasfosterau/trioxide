// `openAsBlob` of node:fs: a blob whose bytes stay in a file until something reads them.

import { closeSync, openSync, readSync, statSync } from 'fs';
import { createBlob } from 'internal/blob';
import { checkObject, checkString, codedError } from 'internal/errors';
import { checkPath } from 'internal/fs/operations';
import { provide } from 'internal/optional';

/** Bytes of a file, which must stay as it was. */
class FilePart {
  constructor(file, start, length) {
    Object.assign(this, { file, start, length });
  }

  subarray(from, to) {
    return new FilePart(this.file, this.start + from, to - from);
  }

  bytes() {
    const { path, size, changed } = this.file;
    let fd;
    try {
      const now = statSync(path);
      if (now.size === size && now.mtimeMs === changed) {
        const bytes = new Uint8Array(this.length);
        fd = openSync(path);
        let at = 0;
        while (at < this.length) {
          const count = readSync(fd, bytes, at, this.length - at, this.start + at);
          if (count === 0) break;
          at += count;
        }
        if (at === this.length) return bytes;
      }
    } catch {
      // Node doesn't say why either.
    } finally {
      if (fd !== undefined) closeSync(fd);
    }
    throw new DOMException('The blob could not be read', 'NotReadableError');
  }
}

function openAsBlob(path, options = {}) {
  checkObject(options, 'options');
  const type = options.type || '';
  checkString(type, 'options.type');
  const own = checkPath(path);
  let stats;
  try {
    stats = statSync(own);
  } catch {
    throw codedError(TypeError, 'ERR_INVALID_ARG_VALUE', 'Unable to open file as blob');
  }
  const file = { path: own, size: stats.size, changed: stats.mtimeMs };
  return Promise.resolve(createBlob(stats.size > 0 ? [new FilePart(file, 0, stats.size)] : [], type));
}

provide('fs/blob', openAsBlob);
