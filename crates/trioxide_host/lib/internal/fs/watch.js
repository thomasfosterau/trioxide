// `fs.watch`, `fs.watchFile` and `fs.promises.watch`.

import { Buffer } from 'buffer';
import { EventEmitter } from 'events';
import {
  AbortError,
  checkBoolean,
  checkFunction,
  checkInteger,
  checkObject,
  codedError,
  fileError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { checkOptions, checkPath, readdir, runCallback, runSync, stat } from 'internal/fs/operations';
import { emptyStats } from 'internal/fs/stats';
import { provide } from 'internal/optional';
import { reference, start, stop } from 'native:watch';
import { basename, join, relative, resolve } from 'path';

const { clearTimeout, setTimeout } = globalThis;
const kStart = Symbol('start');

const shown = (path) => (typeof path === 'string' ? path : Buffer.from(path).toString());

/** Starts a native watcher, which calls `changed` with the kind of event and a name. */
function startNative(path, encoding, changed) {
  const outcome = start(path, (isRename, name) => {
    changed(isRename ? 'rename' : 'change', encoding === 'buffer' ? name : name.toString(encoding || 'utf8'));
  });
  if (!Array.isArray(outcome)) return outcome;
  const error = fileError(outcome, shown(path));
  if (error.code === 'ENOSPC') {
    error.message = `ENOSPC: System limit for number of file watchers reached, watch '${shown(path)}'`;
  }
  error.filename = path;
  throw error;
}

class FSWatcher extends EventEmitter {
  #id = 0;

  [kStart](path, { encoding, persistent }) {
    this.#id = startNative(path, encoding, (type, name) => {
      // What was found before it closed may come after that.
      if (this.#id) this.emit('change', type, name);
    });
    if (!persistent) this.unref();
  }

  // Old programs may call it.
  start() {}

  close() {
    if (!this.#id) return;
    stop(this.#id);
    this.#id = 0;
    process.nextTick(() => this.emit('close'));
  }

  ref() {
    if (this.#id) reference(this.#id, true);
    return this;
  }

  unref() {
    if (this.#id) reference(this.#id, false);
    return this;
  }
}

/** Watches all that is in a directory, which Linux can't by itself, with a watcher for each file and directory. */
class RecursiveWatcher extends EventEmitter {
  #options;
  #root = '';
  #isFile = false;
  #isClosed = false;
  /** The watcher of each path, and whether it is a symbolic link. */
  #entries = new Map();

  constructor(options) {
    super();
    const { encoding, persistent, recursive, signal } = options;
    if (recursive != null) checkBoolean(recursive, 'options.recursive');
    if (persistent != null) checkBoolean(persistent, 'options.persistent');
    checkSignal(signal);
    if (encoding != null && typeof encoding !== 'string') {
      throw invalidArgumentValue('options.encoding', encoding);
    }
    this.#options = { persistent: persistent ?? true, signal };
  }

  [kStart](path) {
    this.#root = resolve(shown(checkPath(path)));
    try {
      const found = runSync(stat(this.#root));
      this.#isFile = found.isFile();
      this.#watch(this.#root, false);
      if (found.isDirectory()) this.#enter(this.#root);
    } catch (error) {
      if (error.code !== 'ENOENT') return;
      error.filename = this.#root;
      throw error;
    }
  }

  /** Watches what is new in a directory. */
  #enter(directory) {
    let entries;
    try {
      entries = runSync(readdir(directory, { withFileTypes: true }));
    } catch (error) {
      this.emit('error', error);
      return;
    }
    for (const entry of entries) {
      if (this.#isClosed) return;
      const path = join(directory, entry.name);
      if (this.#entries.has(path)) continue;
      this.emit('change', 'rename', relative(this.#root, path));
      try {
        this.#watch(path, entry.isSymbolicLink());
        if (entry.isDirectory()) this.#enter(path);
      } catch (error) {
        // It may be gone already.
        if (error.code !== 'ENOENT') this.emit('error', error);
      }
    }
  }

  #watch(path, isLink) {
    if (this.#isClosed || this.#entries.has(path)) return;
    runSync(stat(path));
    const watcher = new FSWatcher();
    watcher[kStart](path, this.#options);
    this.#entries.set(path, { isLink, watcher });
    watcher.on('change', () => this.#changed(path, isLink));
  }

  #changed(path, isLink) {
    if (!this.#entries.has(path)) return;
    let found;
    try {
      found = runSync(stat(path));
    } catch {
      this.#leave(path, true);
      this.emit('change', 'rename', relative(this.#root, path));
      this.#leave(path);
      return;
    }
    if (path === this.#root && this.#isFile) this.emit('change', 'change', basename(path));
    else if (isLink) this.emit('change', 'rename', relative(this.#root, path));
    else if (found.isDirectory()) this.#enter(path);
    else this.emit('change', 'change', relative(this.#root, path));
  }

  /** Stops watching a path, and all that was in it unless it's only that one. */
  #leave(path, isOnly = false) {
    for (const [own, { watcher }] of this.#entries) {
      if (own !== path && (isOnly || !own.startsWith(join(path, '/')))) continue;
      this.#entries.delete(own);
      watcher.close();
    }
  }

  close() {
    if (this.#isClosed) return;
    this.#isClosed = true;
    for (const { watcher } of this.#entries.values()) watcher.close();
    this.#entries.clear();
    this.emit('close');
  }

  ref() {
    for (const { watcher } of this.#entries.values()) watcher.ref();
    return this;
  }

  unref() {
    for (const { watcher } of this.#entries.values()) watcher.unref();
    return this;
  }
}

function checkSignal(signal) {
  if (signal != null && (typeof signal !== 'object' || !('aborted' in signal))) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
}

function watch(path, given, listener) {
  if (typeof given === 'function') listener = given;
  const options = { persistent: true, recursive: false, ...checkOptions(given) };
  const own = checkPath(path);
  const watcher = options.recursive ? new RecursiveWatcher(options) : new FSWatcher();
  watcher[kStart](own, options);
  if (listener) watcher.addListener('change', listener);
  const { signal } = options;
  if (signal?.aborted) {
    process.nextTick(() => watcher.close());
  } else if (signal) {
    const close = () => watcher.close();
    signal.addEventListener('abort', close);
    watcher.once('close', () => signal.removeEventListener('abort', close));
  }
  return watcher;
}

// Files, by looking at them again and again

const COMPARED = ['ctimeMs', 'mtimeMs', 'birthtimeMs', 'size', 'mode', 'uid', 'gid', 'ino', 'dev'];
const NANOSECONDS = ['ctimeNs', 'mtimeNs', 'birthtimeNs'];

class StatWatcher extends EventEmitter {
  #path;
  #isBigint;
  #timer;
  /** How many of those who listen keep the program running, and how many there are. */
  #references = 1;
  #listeners = 1;
  #isStopped = false;
  #stats;
  /** What went wrong the last time. */
  #failure;

  constructor(path, { bigint, interval, persistent }) {
    super();
    this.#path = path;
    this.#isBigint = Boolean(bigint);
    if (!persistent) this.unref();
    checkInteger(interval, 'interval', 0, 2 ** 32 - 1);
    this.#look(Math.max(interval, 1));
  }

  #look(interval) {
    const started = Date.now();
    runCallback(stat(this.#path, { bigint: this.#isBigint }), (error, found) => {
      if (this.#isStopped) return;
      this.#timer = setTimeout(() => this.#look(interval), interval - ((Date.now() - started) % interval));
      if (this.#references === 0) this.#timer.unref();
      this.#found(error, found);
    });
  }

  #found(error, found) {
    const before = this.#stats ?? emptyStats(this.#isBigint);
    if (error) {
      if (this.#failure === error.code) return;
      this.#failure = error.code;
      this.emit('change', emptyStats(this.#isBigint), before);
      return;
    }
    const hasFailed = this.#failure !== undefined;
    this.#failure = undefined;
    const isFirst = this.#stats === undefined && !hasFailed;
    this.#stats = found;
    const names = this.#isBigint ? [...COMPARED, ...NANOSECONDS] : COMPARED;
    if (hasFailed || (!isFirst && names.some((name) => found[name] !== before[name]))) {
      this.emit('change', found, before);
    }
  }

  // Old programs may call it.
  start() {}

  stop() {
    if (this.#isStopped) return;
    this.#isStopped = true;
    clearTimeout(this.#timer);
    process.nextTick(() => this.emit('stop'));
  }

  /** Another one listens too. */
  add() {
    this.#listeners += 1;
    this.#setReferences(this.#references + 1);
  }

  /** One of those who listen, or all of them, no longer do. */
  leave(isEveryone) {
    this.#listeners = isEveryone ? 0 : this.#listeners - 1;
    this.#setReferences(isEveryone ? 0 : this.#references - 1);
  }

  #setReferences(count) {
    this.#references = Math.max(count, 0);
    if (this.#references > 0) this.#timer?.ref();
    else this.#timer?.unref();
  }

  ref() {
    if (this.#references < this.#listeners) this.#setReferences(this.#references + 1);
    return this;
  }

  unref() {
    this.#setReferences(this.#references - 1);
    return this;
  }
}

const watched = new Map();

function watchFile(path, given, listener) {
  const own = resolve(shown(checkPath(path)));
  const hasOptions = given !== null && typeof given === 'object';
  if (!hasOptions) listener = given;
  checkFunction(listener, 'listener');
  let watcher = watched.get(own);
  if (watcher === undefined) {
    watcher = new StatWatcher(own, { interval: 5007, persistent: true, ...(hasOptions ? given : {}) });
    watched.set(own, watcher);
  } else {
    watcher.add();
  }
  watcher.addListener('change', listener);
  return watcher;
}

function unwatchFile(path, listener) {
  const own = resolve(shown(checkPath(path)));
  const watcher = watched.get(own);
  if (watcher === undefined) return;
  if (typeof listener === 'function') {
    const before = watcher.listenerCount('change');
    watcher.removeListener('change', listener);
    if (watcher.listenerCount('change') < before) watcher.leave(false);
  } else {
    watcher.removeAllListeners('change');
    watcher.leave(true);
  }
  if (watcher.listenerCount('change') === 0) {
    watcher.stop();
    watched.delete(own);
  }
}

// As an iterator

function checkIterated(options) {
  const { encoding = 'utf8', maxQueue = 2048, overflow = 'ignore', persistent = true, signal } = options;
  checkBoolean(persistent, 'options.persistent');
  checkInteger(maxQueue, 'options.maxQueue');
  if (overflow !== 'ignore' && overflow !== 'error') {
    throw invalidArgumentValue('options.overflow', overflow, "must be one of: 'ignore', 'error'");
  }
  checkSignal(signal);
  if (encoding && encoding !== 'buffer' && !Buffer.isEncoding(encoding)) {
    throw invalidArgumentValue(encoding, 'encoding', 'is invalid encoding');
  }
  return { encoding, maxQueue, overflow, persistent, signal };
}

async function* watchAsync(path, options = {}) {
  checkObject(options, 'options');
  const { recursive } = options;
  if (recursive != null) checkBoolean(recursive, 'options.recursive');
  const own = checkPath(path);
  const { encoding, maxQueue, overflow, persistent, signal } = checkIterated(options);
  const abortion = () => new AbortError(undefined, { cause: signal.reason });
  if (signal?.aborted) throw abortion();

  const queue = [];
  let failure;
  let wake = () => {};
  const add = (eventType, filename) => {
    if (queue.length < maxQueue) {
      queue.push({ __proto__: null, eventType, filename });
    } else if (overflow === 'error') {
      queue.length = 0;
      const message = `fs.watch() queued more than ${maxQueue} events`;
      failure ??= codedError(Error, 'ERR_FS_WATCH_QUEUE_OVERFLOW', message);
    } else {
      process.emitWarning('fs.watch maxQueue exceeded');
    }
    wake();
  };
  const watcher = recursive ? new RecursiveWatcher(options) : new FSWatcher();
  watcher.on('change', add);
  watcher.on('error', (error) => {
    failure ??= error;
    wake();
  });
  const abort = () => {
    watcher.close();
    wake();
  };
  try {
    signal?.addEventListener('abort', abort, { once: true });
    watcher[kStart](own, { encoding, persistent });
    // What was there before isn't new.
    if (recursive) queue.length = 0;
    while (!signal?.aborted) {
      while (queue.length > 0) yield queue.shift();
      if (failure) throw failure;
      if (signal?.aborted) break;
      await new Promise((resolve) => (wake = resolve));
    }
    throw abortion();
  } finally {
    watcher.close();
    signal?.removeEventListener('abort', abort);
  }
}

provide('watch', { unwatchFile, watch, watchFile });
provide('watch/promises', watchAsync);
