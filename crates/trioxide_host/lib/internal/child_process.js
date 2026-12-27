// `ChildProcess`, over the programs that `native:child` starts.

import { Buffer } from 'buffer';
import { EventEmitter } from 'events';
import { codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { setUpChannel } from 'internal/ipc';
import { _descriptorOf, _stopReading } from 'internal/net';
import { Socket } from 'net';
import { constants } from 'os';
import { inspect } from 'util';
import { kill, reference, run, spawn } from 'native:child';
import { open } from 'native:tcp';

const { errno: ERRORS, signals: SIGNALS } = constants;
const nameOf = (table, number) => Object.keys(table).find((name) => table[name] === number) ?? null;
const errorName = (number) => (number === -4054 ? 'ENOSYS' : (nameOf(ERRORS, -number) ?? 'UNKNOWN'));

/** The error of a call to the system, given its number. */
export function numberedError(errno, syscall) {
  const code = errorName(errno);
  return Object.assign(new Error(`${syscall} ${code}`), { errno, code, syscall });
}

/** The number of a signal that is given by its name or its number. */
export function signalNumber(signal) {
  if (typeof signal === 'number' && nameOf(SIGNALS, signal) !== null) return signal;
  if (typeof signal === 'string') {
    const number = SIGNALS[signal.toUpperCase()];
    if (number) return number;
  }
  throw codedError(TypeError, 'ERR_UNKNOWN_SIGNAL', `Unknown signal: ${signal}`);
}

export function stdioList(stdio, channel) {
  let list;
  if (stdio === 'ignore' || stdio === 'overlapped' || stdio === 'pipe') list = [stdio, stdio, stdio];
  else if (stdio === 'inherit') list = [0, 1, 2];
  else throw invalidArgumentValue('stdio', stdio);
  if (channel) list.push(channel);
  return list;
}

/** What each descriptor of a program is: `{ fd }`, with nothing for none and -1 for a pipe. */
export function readStdio(stdio, isSync) {
  if (typeof stdio === 'string') stdio = stdioList(stdio);
  else if (!Array.isArray(stdio)) throw invalidArgumentValue('stdio', stdio);
  let channel;
  const list = Array.from({ length: Math.max(3, stdio.length) }, (_, index) => {
    const own = stdio[index] ?? (index < 3 ? 'pipe' : 'ignore');
    if (own === 'ignore') return {};
    if (own === 'pipe' || own === 'overlapped' || (typeof own === 'number' && own < 0)) return { fd: -1 };
    if (own === 'inherit') return { fd: index };
    if (own === 'ipc') {
      if (isSync) throw codedError(Error, 'ERR_IPC_SYNC_FORK', 'IPC cannot be used with synchronous forks');
      if (channel !== undefined) {
        throw codedError(Error, 'ERR_IPC_ONE_PIPE', 'Child process can have only one IPC pipe');
      }
      channel = index;
      return { fd: -1 };
    }
    if (typeof own === 'number') return { fd: own };
    if (own instanceof Socket) {
      const fd = _descriptorOf(own);
      if (fd !== -1) return { fd, stream: own };
    }
    if (typeof own.fd === 'number') return { fd: own.fd };
    if (ArrayBuffer.isView(own) || typeof own === 'string') {
      // As in Node, which then has one descriptor less.
      if (isSync) return undefined;
      throw codedError(
        TypeError,
        'ERR_INVALID_SYNC_FORK_INPUT',
        `Asynchronous forks do not support Buffer, TypedArray, DataView or string input: ${inspect(own)}`,
      );
    }
    throw invalidArgumentValue('stdio', own);
  }).filter(Boolean);
  return { list, channel };
}

const request = ({ file, args, envPairs, cwd, detached, uid, gid }, list) => [
  file,
  args,
  envPairs,
  cwd ?? undefined,
  list.map(({ fd }) => fd),
  detached,
  uid ?? undefined,
  gid ?? undefined,
];

/** The errors that programs get as an event. The others are thrown. */
const LATER = ['EACCES', 'EAGAIN', 'EMFILE', 'ENFILE', 'ENOENT'];

const kId = Symbol('kId');
const kExited = Symbol('kExited');

export function ChildProcess() {
  EventEmitter.call(this);
  this._closesNeeded = 1;
  this._closesGot = 0;
  this.connected = false;
  this.signalCode = null;
  this.exitCode = null;
  this.killed = false;
  this.spawnfile = null;
  Object.defineProperty(this, kId, { value: undefined, writable: true });
}
Object.setPrototypeOf(ChildProcess.prototype, EventEmitter.prototype);
Object.setPrototypeOf(ChildProcess, EventEmitter);

function maybeClose(child) {
  child._closesGot++;
  if (child._closesGot === child._closesNeeded) child.emit('close', child.exitCode, child.signalCode);
}

/** The streams that other programs read. */
const givenAway = new WeakSet();

/** Once a program has ended nothing may be left that its output waits for. */
function readRest(child) {
  for (const stream of child.stdio ?? []) {
    if (stream?.readable && !givenAway.has(stream)) stream.resume();
  }
}

Object.assign(ChildProcess.prototype, {
  spawn(options) {
    if (options === null || typeof options !== 'object') throw invalidArgumentType('options', 'of type object', options);
    const { list, channel } = readStdio(options.stdio || 'pipe', false);
    const { serialization } = options;
    if (serialization !== undefined && serialization !== 'json') {
      const text = "must be one of: undefined, 'json', 'advanced'";
      if (serialization !== 'advanced') throw invalidArgumentValue('options.serialization', serialization, text);
      throw codedError(Error, 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', "Compiled programs only have the serialization 'json'");
    }
    options.envPairs ??= [];
    if (channel !== undefined) {
      options.envPairs.push('NODE_CHANNEL_FD', String(channel), 'NODE_CHANNEL_SERIALIZATION_MODE', 'json');
    }
    if (typeof options.file !== 'string') throw invalidArgumentType('options.file', 'of type string', options.file);
    this.spawnfile = options.file;
    options.args ??= [];
    if (!Array.isArray(options.args)) throw invalidArgumentType('options.args', 'an instance of Array', options.args);
    this.spawnargs = options.args;

    const started = spawn(...request(options, list), (code, signal) => this[kExited](code, signal));
    let pipes = [];
    if (typeof started !== 'number') {
      [this[kId], this.pid, pipes] = started;
      process.nextTick(() => this.emit('spawn'));
    } else {
      if (!LATER.includes(errorName(started))) throw numberedError(started, 'spawn');
      this.pid = undefined;
      process.nextTick(() => this[kExited](started));
    }

    this.stdio = list.map(({ fd, stream }, index) => {
      if (index === channel) {
        this._closesNeeded++;
        return null;
      }
      // The other program reads it from now on.
      if (stream) {
        stream.pause();
        _stopReading(stream);
        givenAway.add(stream);
      }
      if (fd !== -1) return null;
      const handle = pipes[index] === undefined ? undefined : open(pipes[index]);
      const socket = new Socket({ handle, readable: index > 0, writable: true });
      if (index > 0) {
        this._closesNeeded++;
        socket.on('close', () => maybeClose(this));
      }
      return socket;
    });
    [this.stdin, this.stdout, this.stderr] = this.stdio;
    if (pipes[channel] !== undefined) setUpChannel(this, pipes[channel], () => maybeClose(this));
    else if (channel !== undefined) this._closesNeeded--;
    return typeof started === 'number' ? started : 0;
  },

  [kExited](code, signal) {
    this[kId] = undefined;
    if (signal) this.signalCode = nameOf(SIGNALS, signal);
    else this.exitCode = code;
    this.stdin?.destroy();
    if (code < 0) {
      const error = numberedError(code, this.spawnfile ? `spawn ${this.spawnfile}` : 'spawn');
      if (this.spawnfile) error.path = this.spawnfile;
      error.spawnargs = this.spawnargs.slice(1);
      for (const stream of this.stdio) stream?.destroy();
      this.emit('error', error);
    } else this.emit('exit', this.exitCode, this.signalCode);
    process.nextTick(readRest, this);
    maybeClose(this);
  },

  kill(signal) {
    const number = signal === 0 ? 0 : signalNumber(signal === undefined ? 'SIGTERM' : signal);
    if (this[kId] === undefined) return false;
    const failed = kill(this[kId], number);
    if (failed === 0) {
      this.killed = true;
      return true;
    }
    const code = errorName(failed);
    if (code === 'EINVAL' || code === 'ENOSYS') throw numberedError(failed, 'kill');
    if (code !== 'ESRCH') this.emit('error', numberedError(failed, 'kill'));
    return false;
  },
  [Symbol.dispose]() {
    if (!this.killed) this.kill();
  },
  ref() {
    if (this[kId] !== undefined) reference(this[kId], true);
  },
  unref() {
    if (this[kId] !== undefined) reference(this[kId], false);
  },
});

/** Runs a program to its end. */
export function runSync(options) {
  const { stdio, input, encoding } = options;
  const { list } = readStdio(stdio || 'pipe', true);
  const inputs = [];
  if (input) {
    list[0] = { fd: -1 };
    if (ArrayBuffer.isView(input)) inputs.push(input);
    else if (typeof input === 'string') inputs.push(Buffer.from(input, encoding === 'buffer' ? undefined : encoding));
    else {
      const expected = 'of type string or an instance of Buffer, TypedArray, or DataView';
      throw invalidArgumentType('options.stdio[0]', expected, input);
    }
  }
  const { timeout, maxBuffer, killSignal } = options;
  const all = run(...request(options, list), inputs, timeout ?? undefined, maxBuffer ?? undefined, killSignal ?? SIGNALS.SIGTERM);
  const [pid, failed, status, signal, outputs] = all;
  const result = { status: status ?? null, signal: signal ? nameOf(SIGNALS, signal) : null, output: null, pid };
  if (outputs !== undefined) result.output = outputs.map((output) => output ?? null);
  if (result.output && encoding && encoding !== 'buffer') {
    result.output = result.output.map((output) => output && output.toString(encoding));
  }
  const shown = failed === undefined ? {} : { error: numberedError(failed, `spawnSync ${options.file}`) };
  Object.assign(shown, result, { stdout: result.output?.[1], stderr: result.output?.[2] });
  if (shown.error) Object.assign(shown.error, { path: options.file, spawnargs: options.args.slice(1) });
  return shown;
}
