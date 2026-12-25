// node:tty

import { codedError, systemError } from 'internal/errors';
import { getColorDepth, hasColors } from 'internal/util/color_depth';
import { clearLine, clearScreenDown, cursorTo, moveCursor } from 'internal/readline/cursor';
import { Socket } from 'net';
import { open } from 'native:tcp';
import { is_terminal, set_raw, window_size, write } from 'native:tty';

const ERRORS = { __proto__: null, 5: 'EIO', 9: 'EBADF', 25: 'ENOTTY' };
const failure = (number, syscall) => systemError([ERRORS[number] ?? 'EINVAL', -number], syscall);

export const isatty = (fd) => Number.isInteger(fd) && fd >= 0 && fd <= 0x7fffffff && is_terminal(fd);

function check(fd) {
  if (fd >> 0 !== fd || fd < 0) {
    const shown = typeof fd === 'number' ? String(fd) : `${fd}`;
    throw codedError(RangeError, 'ERR_INVALID_FD', `"fd" must be a positive integer: ${shown}`);
  }
  if (!is_terminal(fd)) {
    const info = { errno: -22, message: 'invalid argument', code: 'EINVAL', syscall: 'uv_tty_init' };
    const error = codedError(Error, 'ERR_TTY_INIT_FAILED', `TTY initialization failed: ${info.syscall} returned ${info.code} (${info.message})`);
    error.name = 'SystemError';
    throw Object.assign(error, { info, errno: info.errno, syscall: info.syscall });
  }
}

export function ReadStream(fd, options) {
  if (!(this instanceof ReadStream)) return new ReadStream(fd, options);
  check(fd);
  Socket.call(this, { readableHighWaterMark: 0, handle: open(fd), pauseOnCreate: true, ...options });
  Object.defineProperty(this, '_fd', { value: fd });
  this.isRaw = false;
  this.isTTY = true;
}
Object.setPrototypeOf(ReadStream.prototype, Socket.prototype);
Object.setPrototypeOf(ReadStream, Socket);

ReadStream.prototype.setRawMode = function (isRaw) {
  const failed = set_raw(this._fd, Boolean(isRaw));
  if (failed !== 0) this.emit('error', failure(failed, 'setRawMode'));
  else this.isRaw = Boolean(isRaw);
  return this;
};

export function WriteStream(fd) {
  if (!(this instanceof WriteStream)) return new WriteStream(fd);
  check(fd);
  Socket.call(this, { readableHighWaterMark: 0, readable: false });
  Object.defineProperty(this, '_fd', { value: fd });
  const size = window_size(fd);
  if (size !== undefined) [this.columns, this.rows] = size;
}
Object.setPrototypeOf(WriteStream.prototype, Socket.prototype);
Object.setPrototypeOf(WriteStream, Socket);

// Each write is over when it returns, so nothing is lost or comes too late when the program ends.
const writeNow = {
  _write(chunk, encoding, callback) {
    this._bytesDispatched += typeof chunk === 'string' ? Buffer.byteLength(chunk, encoding) : chunk.length;
    const failed = write(this._fd, chunk, encoding);
    callback(failed === 0 ? undefined : failure(failed, 'write'));
  },
  _writev: undefined,
  _final(callback) {
    callback();
  },
  _read() {},
  _refreshSize() {
    const size = window_size(this._fd);
    if (size === undefined) {
      this.emit('error', failure(25, 'getWindowSize'));
    } else if (size[0] !== this.columns || size[1] !== this.rows) {
      [this.columns, this.rows] = size;
      this.emit('resize');
    }
  },
};
Object.assign(WriteStream.prototype, writeNow, {
  isTTY: true,
  getColorDepth,
  hasColors,
  cursorTo(x, y, callback) {
    return cursorTo(this, x, y, callback);
  },
  moveCursor(dx, dy, callback) {
    return moveCursor(this, dx, dy, callback);
  },
  clearLine(direction, callback) {
    return clearLine(this, direction, callback);
  },
  clearScreenDown(callback) {
    return clearScreenDown(this, callback);
  },
  getWindowSize() {
    return [this.columns, this.rows];
  },
});

export default { isatty, ReadStream, WriteStream };
