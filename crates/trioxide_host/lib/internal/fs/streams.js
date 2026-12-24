// The streams of node:fs.

import { Buffer } from 'buffer';
import fs from 'fs';
import {
  checkBoolean,
  checkFunction,
  checkInteger,
  codedError,
  invalidArgumentType,
  outOfRange,
} from 'internal/errors';
import { checkDescriptor, checkOptions, checkPath } from 'internal/fs/operations';
import { provide } from 'internal/fs/optional';
import { Readable, Writable, finished } from 'stream';

const kFs = Symbol('kFs');
const kIsBusy = Symbol('kIsPerformingIO');
const kIdle = Symbol('kIoDone');

const isHandle = (value) => value !== null && typeof value === 'object' && typeof value.createReadStream === 'function';

/** A `FileHandle` as the functions of node:fs that a stream calls. */
function functionsOf(handle, release) {
  const call = (promise, callback, name, other) => {
    promise.then(
      (result) => callback(null, name && result[name], other),
      (error) => callback(error, 0, other),
    );
  };
  return {
    open: () => {},
    close(_, callback) {
      release();
      call(handle.close(), callback);
    },
    fsync: (_, callback) => call(handle.sync(), callback),
    read: (_, view, offset, length, position, callback) =>
      call(handle.read(view, offset, length, position), callback, 'bytesRead', view),
    write: (_, view, offset, length, position, callback) =>
      call(handle.write(view, offset, length, position), callback, 'bytesWritten', view),
    writev: (_, views, position, callback) =>
      call(handle.writev(views, position), callback, 'bytesWritten', views),
  };
}

/** What both kinds have before they are streams: where they read or write. */
function setUp(stream, path, options, flags) {
  const { fd } = options;
  if (fd == null) {
    stream.fd = null;
    stream[kFs] = options.fs || fs;
    checkFunction(stream[kFs].open, 'options.fs.open');
    stream.path = checkPath(path);
    stream.flags = options.flags === undefined ? flags : options.flags;
    stream.mode = options.mode === undefined ? 0o666 : options.mode;
  } else if (typeof fd === 'number') {
    stream[kFs] = options.fs || fs;
    stream.fd = checkDescriptor(fd);
  } else if (isHandle(fd)) {
    if (options.fs) {
      throw codedError(
        Error,
        'ERR_METHOD_NOT_IMPLEMENTED',
        'The FileHandle with fs method is not implemented',
      );
    }
    const release = fd.hold();
    stream[kFs] = functionsOf(fd, release);
    fd.on('close', stream.close.bind(stream));
    stream.fd = checkDescriptor(fd.fd);
  } else {
    throw invalidArgumentType('options.fd', 'of type number or an instance of FileHandle', fd);
  }
  stream.start = options.start;
  stream.pos = undefined;
  stream[kIsBusy] = false;
  if (stream.start !== undefined) {
    checkInteger(stream.start, 'start', 0);
    stream.pos = stream.start;
  }
}

function openFile(stream, callback) {
  if (typeof stream.fd === 'number') {
    callback();
    return;
  }
  stream[kFs].open(stream.path, stream.flags, stream.mode, (error, fd) => {
    if (error) {
      callback(error);
      return;
    }
    stream.fd = fd;
    callback();
    stream.emit('open', fd);
    stream.emit('ready');
  });
}

function closeFile(stream, error, callback) {
  // A descriptor of 0 stays open too, as in Node.
  if (!stream.fd) {
    callback(error);
    return;
  }
  const { fd } = stream;
  const close = (reason) => {
    stream[kFs].close(fd, (failure) => callback(failure || reason));
    stream.fd = null;
  };
  if (stream.flush) stream[kFs].fsync(fd, (failure) => close(error || failure));
  else close(error);
}

/** Closes a file once nothing reads or writes it. */
function destroy(error, callback) {
  if (this[kIsBusy]) {
    this.once(kIdle, (failure) => closeFile(this, error || failure, callback));
  } else {
    closeFile(this, error, callback);
  }
}

export function ReadStream(path, options) {
  if (!(this instanceof ReadStream)) return new ReadStream(path, options);
  const own = { ...checkOptions(options) };
  own.highWaterMark ??= 64 * 1024;
  setUp(this, path, own, 'r');
  own.autoDestroy = own.autoClose === undefined ? true : own.autoClose;
  this.end = own.end;
  this.bytesRead = 0;
  if (this.end === undefined) this.end = Infinity;
  else if (this.end !== Infinity) {
    checkInteger(this.end, 'end', 0);
    if (this.start !== undefined && this.start > this.end) {
      throw outOfRange('start', `<= "end" (here: ${this.end})`, this.start);
    }
  }
  Readable.call(this, own);
}
Object.setPrototypeOf(ReadStream.prototype, Readable.prototype);
Object.setPrototypeOf(ReadStream, Readable);

ReadStream.prototype._construct = function _construct(callback) {
  openFile(this, callback);
};

ReadStream.prototype._read = function _read(size) {
  const at = this.pos === undefined ? this.bytesRead : this.pos;
  const length = Math.min(this.end - at + 1, size);
  if (length <= 0) {
    this.push(null);
    return;
  }
  this[kIsBusy] = true;
  const chunk = Buffer.allocUnsafeSlow(length);
  this[kFs].read(this.fd, chunk, 0, length, this.pos, (error, count) => {
    this[kIsBusy] = false;
    if (this.destroyed) {
      this.emit(kIdle, error);
      return;
    }
    if (error) {
      if (this.autoClose) this.destroy(error);
      else this.emit('error', error);
      return;
    }
    if (count === 0) {
      this.push(null);
      return;
    }
    if (this.pos !== undefined) this.pos += count;
    this.bytesRead += count;
    this.push(count === length ? chunk : Buffer.from(chunk.subarray(0, count)));
  });
};

ReadStream.prototype._destroy = destroy;

ReadStream.prototype.close = function close(callback) {
  if (typeof callback === 'function') finished(this, callback);
  this.destroy();
};

export function WriteStream(path, options) {
  if (!(this instanceof WriteStream)) return new WriteStream(path, options);
  const own = { ...checkOptions(options), decodeStrings: true };
  setUp(this, path, own, 'w');
  own.autoDestroy = own.autoClose === undefined ? true : own.autoClose;
  if (!this[kFs].write && !this[kFs].writev) {
    throw invalidArgumentType('options.fs.write', 'of type function', this[kFs].write);
  }
  this.flush = own.flush ?? false;
  checkBoolean(this.flush, 'options.flush');
  if (!this[kFs].write) this._write = null;
  if (!this[kFs].writev) this._writev = null;
  this.bytesWritten = 0;
  Writable.call(this, own);
  if (own.encoding) this.setDefaultEncoding(own.encoding);
}
Object.setPrototypeOf(WriteStream.prototype, Writable.prototype);
Object.setPrototypeOf(WriteStream, Writable);

WriteStream.prototype._construct = ReadStream.prototype._construct;

/** Writes until everything is, since a file may take a part at a time. */
function writeAll(stream, chunks, size, callback) {
  const start = stream.pos;
  if (start !== undefined) stream.pos += size;
  stream[kIsBusy] = true;
  const end = (error) => {
    stream[kIsBusy] = false;
    callback(error);
    if (stream.destroyed) stream.emit(kIdle, error);
  };
  let left = size;
  let stalls = 0;
  const next = (rest) => {
    const onWritten = (error, written) => {
      const count = error ? 0 : written;
      if (error && error.code !== 'EAGAIN') {
        end(error);
        return;
      }
      if (stream.destroyed) {
        end(codedError(Error, 'ERR_STREAM_DESTROYED', 'Cannot call write after a stream was destroyed'));
        return;
      }
      stream.bytesWritten += count;
      left -= count;
      stalls = count ? 0 : stalls + 1;
      if (left === 0) end();
      else if (stalls > 5) end(codedError(Error, 'ERR_SYSTEM_ERROR', 'A system error occurred: write failed'));
      else next([(rest.length === 1 ? rest[0] : Buffer.concat(rest)).subarray(count)]);
    };
    const position = start === undefined ? undefined : start + size - left;
    if (rest.length === 1 && stream[kFs].write) {
      stream[kFs].write(stream.fd, rest[0], 0, left, position, onWritten);
    } else {
      stream[kFs].writev(stream.fd, rest, position, onWritten);
    }
  };
  next(chunks);
}

WriteStream.prototype._write = function _write(chunk, encoding, callback) {
  writeAll(this, [chunk], chunk.length, callback);
};

WriteStream.prototype._writev = function _writev(data, callback) {
  const chunks = data.map(({ chunk }) => chunk);
  const size = chunks.reduce((sum, { length }) => sum + length, 0);
  writeAll(this, chunks, size, callback);
};

WriteStream.prototype._destroy = destroy;

WriteStream.prototype.close = function close(callback) {
  if (callback) {
    if (this.closed) {
      process.nextTick(callback);
      return;
    }
    this.on('close', callback);
  }
  if (!this.autoClose) this.on('finish', this.destroy);
  this.end();
};

WriteStream.prototype.destroySoon = WriteStream.prototype.end;

for (const [{ prototype }, state] of [
  [ReadStream, '_readableState'],
  [WriteStream, '_writableState'],
]) {
  Object.defineProperty(prototype, 'autoClose', {
    get() {
      return this[state].autoDestroy;
    },
    set(value) {
      this[state].autoDestroy = value;
    },
  });
  Object.defineProperty(prototype, 'pending', {
    get() {
      return this.fd === null;
    },
    configurable: true,
  });
}

provide('streams', { ReadStream, WriteStream });
