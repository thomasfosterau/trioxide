// Directories that are read an entry at a time.

import { checkFunction, codedError } from 'internal/errors';
import { Dirent } from 'internal/fs/stats';
import { join } from 'path';

const closedError = () => codedError(Error, 'ERR_DIR_CLOSED', 'Directory handle was closed');

export class Dir {
  #path;
  #current;
  #read;
  #options;
  #forms;
  #entries = [];
  #directories = [];
  #isClosed = false;
  /** Asynchronous operations wait for those before them. */
  #pending = 0;
  #last = Promise.resolve();

  constructor(path, read, options, forms) {
    this.#path = path;
    this.#current = path;
    this.#read = read;
    this.#options = options;
    this.#forms = forms;
  }

  get path() {
    return this.#path;
  }

  *#next() {
    const { bufferSize, encoding, recursive } = this.#options;
    const { entriesOf, operation } = this.#forms;
    while (this.#entries.length === 0) {
      if (!this.#read) return null;
      const read = this.#read;
      const found = yield operation((done) => read(bufferSize, encoding, done), this.#current);
      if (found === null) {
        read(0);
        this.#current = this.#directories.shift();
        this.#read = this.#current === undefined ? undefined : yield entriesOf(this.#current);
        continue;
      }
      const { names, kinds } = found;
      names.forEach((name, i) => this.#entries.push(new Dirent(name, kinds[i], this.#current)));
    }
    const entry = this.#entries.shift();
    if (recursive && entry.isDirectory()) {
      this.#directories.push(join(String(entry.parentPath), String(entry.name)));
    }
    return entry;
  }

  #end() {
    this.#isClosed = true;
    this.#read?.(0);
    this.#read = undefined;
  }

  #enqueue(act) {
    this.#pending += 1;
    const own = this.#last.then(act).finally(() => (this.#pending -= 1));
    this.#last = own.catch(() => {});
    return own;
  }

  #checkSync() {
    if (this.#isClosed) throw closedError();
    if (this.#pending > 0) {
      throw codedError(
        Error,
        'ERR_DIR_CONCURRENT_OPERATION',
        'Cannot do synchronous work on directory handle with concurrent asynchronous operations',
      );
    }
  }

  read(...args) {
    if (args.length > 0) checkFunction(args[0], 'callback');
    if (this.#isClosed) {
      if (args.length > 0) throw closedError();
      return Promise.reject(closedError());
    }
    const own = this.#enqueue(() => this.#forms.runPromise(this.#next()));
    if (args.length === 0) return own;
    return settle(own, args[0]);
  }

  readSync() {
    this.#checkSync();
    return this.#forms.runSync(this.#next());
  }

  close(callback) {
    if (callback !== undefined) checkFunction(callback, 'callback');
    const own = this.#isClosed
      ? Promise.reject(closedError())
      : this.#enqueue(() => this.#end());
    return callback === undefined ? own : settle(own, callback);
  }

  closeSync() {
    this.#checkSync();
    this.#end();
  }

  async *entries() {
    try {
      let entry = await this.read();
      while (entry !== null) {
        yield entry;
        entry = await this.read();
      }
    } finally {
      await this.close();
    }
  }

  [Symbol.dispose]() {
    if (!this.#isClosed) this.closeSync();
  }

  async [Symbol.asyncDispose]() {
    if (!this.#isClosed) await this.close();
  }
}

Object.defineProperty(Dir.prototype, Symbol.asyncIterator, {
  value: Dir.prototype.entries,
  writable: true,
  configurable: true,
});

function settle(promise, callback) {
  promise.then(
    (value) => process.nextTick(callback, null, ...(value === undefined ? [] : [value])),
    (error) => process.nextTick(callback, error),
  );
}
