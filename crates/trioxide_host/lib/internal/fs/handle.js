// The open files of node:fs/promises.

import { EventEmitter } from 'events';
import { Buffer } from 'buffer';
import { checkBoolean, checkObject, codedError } from 'internal/errors';
import * as operations from 'internal/fs/operations';
import { required } from 'internal/fs/optional';
import { StringDecoder } from 'string_decoder';

const { abortedBy, checkOptions, runPromise } = operations;

const invalidState = (message) => codedError(Error, 'ERR_INVALID_STATE', `Invalid state: ${message}`);

export class FileHandle extends EventEmitter {
  #fd;
  /** Closing waits for what still uses it. */
  #uses = 1;
  #closing;
  #settle;
  #isLocked = false;

  constructor(fd) {
    super();
    this.#fd = fd;
    this.close = this.close.bind(this);
  }

  get fd() {
    return this.#fd;
  }

  /** Keeps it open until what this returns is called, for streams. */
  hold() {
    this.#uses += 1;
    let isHeld = true;
    return () => {
      if (isHeld) this.#release();
      isHeld = false;
    };
  }

  async #use(syscall, act) {
    if (this.#fd === -1) {
      throw Object.assign(new Error('file closed'), { code: 'EBADF', syscall });
    }
    this.#uses += 1;
    try {
      return await act(this.#fd);
    } finally {
      this.#release();
    }
  }

  #release() {
    this.#uses -= 1;
    if (this.#uses > 0) return;
    const fd = this.#fd;
    this.#fd = -1;
    this.#settle(runPromise(operations.close(fd)));
  }

  close() {
    if (this.#fd === -1 && !this.#closing) return Promise.resolve();
    if (this.#closing) return this.#closing;
    const closed = new Promise((resolve) => (this.#settle = resolve));
    this.#closing = closed.finally(() => (this.#closing = undefined));
    this.#release();
    this.emit('close');
    return this.#closing;
  }

  async [Symbol.asyncDispose]() {
    await this.close();
  }

  appendFile(data, options) {
    return this.#use('write', (fd) => writeAll(fd, data, options));
  }

  writeFile(data, options) {
    return this.#use('write', (fd) => writeAll(fd, data, options));
  }

  readFile(options) {
    return this.#use('read', (fd) => runPromise(operations.readFile(fd, options)));
  }

  chmod(mode) {
    return this.#use('fchmod', (fd) => runPromise(operations.fchmod(fd, mode)));
  }

  chown(user, group) {
    return this.#use('fchown', (fd) => runPromise(operations.fchown(fd, user, group)));
  }

  datasync() {
    return this.#use('fdatasync', (fd) => runPromise(operations.fdatasync(fd)));
  }

  sync() {
    return this.#use('fsync', (fd) => runPromise(operations.fsync(fd)));
  }

  stat(options) {
    return this.#use('fstat', (fd) => runPromise(operations.fstat(fd, options)));
  }

  truncate(length) {
    return this.#use('ftruncate', (fd) => runPromise(operations.ftruncate(fd, length)));
  }

  utimes(atime, mtime) {
    return this.#use('futime', (fd) => runPromise(operations.futimes(fd, atime, mtime)));
  }

  read(first, ...given) {
    return this.#use('read', async (fd) => {
      let place = given;
      let buffer = first;
      if (!ArrayBuffer.isView(first)) {
        if (first != null) checkObject(first, 'options');
        buffer = first?.buffer ?? Buffer.alloc(16384);
        place = [first];
      }
      const own = operations.readInto(fd, buffer, place);
      return { __proto__: null, bytesRead: own ? await runPromise(own) : 0, buffer };
    });
  }

  readv(buffers, position) {
    return this.#use('read', async (fd) => {
      operations.checkViews(buffers);
      const own = operations.readv(fd, buffers, operations.numeric(position));
      return { __proto__: null, bytesRead: await runPromise(own), buffers };
    });
  }

  write(buffer, ...given) {
    return this.#use('write', async (fd) => {
      const isEmpty = buffer?.byteLength === 0;
      const own = isEmpty ? undefined : operations.writeFrom(fd, buffer, given);
      return { __proto__: null, bytesWritten: own ? await runPromise(own) : 0, buffer };
    });
  }

  writev(buffers, position) {
    return this.#use('write', async (fd) => {
      operations.checkViews(buffers);
      const own = operations.writev(fd, buffers, operations.numeric(position));
      const isEmpty = buffers.length === 0;
      return { __proto__: null, bytesWritten: isEmpty ? 0 : await runPromise(own), buffers };
    });
  }

  createReadStream(options) {
    const { ReadStream } = required('streams', '`createReadStream`');
    return new ReadStream(undefined, { ...options, fd: this });
  }

  createWriteStream(options) {
    const { WriteStream } = required('streams', '`createWriteStream`');
    return new WriteStream(undefined, { ...options, fd: this });
  }

  readLines(options) {
    const { ReadStream } = required('streams', '`readLines`');
    return new Lines(new ReadStream(undefined, { ...options, fd: this }));
  }

  readableWebStream(options = {}) {
    if (this.#fd === -1) throw invalidState('The FileHandle is closed');
    if (this.#closing) throw invalidState('The FileHandle is closing');
    if (this.#isLocked) throw invalidState('The FileHandle is locked');
    checkObject(options, 'options');
    const { autoClose = false } = options;
    checkBoolean(autoClose, 'options.autoClose');
    const { ReadableStream } = globalThis;
    if (!ReadableStream) required('web', '`readableWebStream`');
    this.#isLocked = true;
    const release = this.hold();
    const end = async () => {
      release();
      if (autoClose) await this.close();
    };
    return new ReadableStream({
      type: 'bytes',
      autoAllocateChunkSize: 16384,
      pull: async (controller) => {
        const { view } = controller.byobRequest;
        const { bytesRead } = await this.read(view, 0, view.byteLength);
        if (bytesRead === 0) {
          controller.close();
          await end();
        }
        controller.byobRequest.respond(bytesRead);
      },
      cancel: end,
    });
  }
}

/** The lines of a stream, as far as an interface of node:readline has them. */
class Lines {
  #stream;

  constructor(stream) {
    this.#stream = stream;
  }

  close() {
    this.#stream.destroy();
  }

  async *[Symbol.asyncIterator]() {
    const decoder = new StringDecoder('utf8');
    let rest = '';
    for await (const chunk of this.#stream) {
      const lines = (rest + (typeof chunk === 'string' ? chunk : decoder.write(chunk))).split(
        /\r\n|\n|\r(?!$)/,
      );
      rest = lines.pop();
      yield* lines;
    }
    rest += decoder.end();
    if (rest !== '') yield rest.replace(/\r$/, '');
  }
}

const isIterable = (data) =>
  data != null &&
  typeof data !== 'string' &&
  !ArrayBuffer.isView(data) &&
  Boolean(data[Symbol.asyncIterator] ?? data[Symbol.iterator]);

/** Writes data, or each of what gives data, on from where a file is. */
async function writeAll(fd, data, options) {
  if (!isIterable(data)) {
    await runPromise(operations.writeFile(fd, data, options));
    return;
  }
  const { encoding, signal } = checkOptions(options, { encoding: 'utf8' });
  if (signal?.aborted) throw abortedBy(signal);
  for await (const chunk of data) {
    if (signal?.aborted) throw abortedBy(signal);
    await runPromise(operations.writeFile(fd, operations.checkData(chunk, encoding)));
  }
}

export { isIterable };
