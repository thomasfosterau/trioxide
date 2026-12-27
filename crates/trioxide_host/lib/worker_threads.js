// `node:worker_threads`. A worker runs a module of the program on a thread of its own, where this
// module comes first: it sets up `process` there, and the port to the parent.

import EventEmitter from 'events';
import { BroadcastChannel, receiveBroadcast } from 'internal/broadcast';
import { checkString, codedError, invalidArgumentType } from 'internal/errors';
import { isUrl } from 'internal/file_url';
import { MessageChannel, MessagePort, createPort, isPort, portsToSend, receiveMessage } from 'internal/messaging';
import { provided, required } from 'internal/optional';
import { utilization_of as utilizationOf } from 'native:performance';
import { packError, unpackError } from 'internal/worker/errors';
import { isAbsolute, resolve } from 'path';
import { fileURLToPath } from 'url';
import { create_mailbox } from 'native:mailbox';
import { clone_message, keep_running } from 'native:messaging';
import {
  is_untransferable, mark, set_error_packer, start_worker, stop_worker, take_start_data, thread_id, worker_load,
} from 'native:threads';

const SHARE_ENV = Symbol.for('nodejs.worker_threads.SHARE_ENV');
/** How long a worker that was terminated may take to notice, in milliseconds */
const PATIENCE = 100;

const threadId = thread_id();
const isMainThread = threadId === 0;
const isInternalThread = false;
const start = take_start_data();
const threadName = start?.name ?? '';
const workerData = isMainThread ? null : start.workerData;
const parentPort = isMainThread ? null : createPort(...start.port);
const resourceLimits = start?.resourceLimits ?? {};
const environmentData = start?.environmentData ?? new Map();

if (!isMainThread) {
  process.argv = [process.argv[0], start.path, ...start.argv];
  process.env = start.env;
  set_error_packer(packError);
}

function setEnvironmentData(key, value) {
  if (value === undefined) environmentData.delete(key);
  else environmentData.set(key, value);
}

function getEnvironmentData(key) {
  return environmentData.get(key);
}

function pathOf(filename) {
  if (isUrl(filename)) return fileURLToPath(filename);
  if (typeof filename !== 'string') {
    throw invalidArgumentType('filename', 'of type string or an instance of URL', filename);
  }
  if (!isAbsolute(filename) && !/^\.\.?[\\/]/.test(filename)) {
    throw codedError(
      TypeError,
      'ERR_WORKER_PATH',
      'The worker script or module filename must be an absolute path or a relative path starting with '
        + `'./' or '../'. Received ${JSON.stringify(filename)}`,
    );
  }
  return resolve(filename);
}

function environmentOf(env) {
  if (env === SHARE_ENV) {
    throw codedError(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'The threads of a compiled program can\'t share process.env');
  }
  if (env == null) return { ...process.env };
  if (typeof env !== 'object') {
    throw invalidArgumentType(
      'options.env',
      'of type object or one of undefined, null, or worker_threads.SHARE_ENV',
      env,
    );
  }
  return Object.fromEntries(Object.entries(env).map(([key, value]) => [key, `${value}`]));
}

const LIMITS = ['maxYoungGenerationSizeMb', 'maxOldGenerationSizeMb', 'codeRangeSizeMb', 'stackSizeMb'];

/** Only what the program asked for: nothing enforces these. */
function limitsOf(limits) {
  const own = { maxYoungGenerationSizeMb: -1, maxOldGenerationSizeMb: -1, codeRangeSizeMb: -1, stackSizeMb: 4 };
  if (typeof limits !== 'object' || limits === null) return own;
  for (const name of LIMITS) {
    if (typeof limits[name] === 'number') own[name] = limits[name];
  }
  return own;
}

function checkArray(value, name) {
  if (!Array.isArray(value)) throw invalidArgumentType(name, 'an instance of Array', value);
}

class Worker extends EventEmitter {
  /** `undefined` once it has ended */
  #thread;
  #port;
  #name = '';
  #limits;
  #isReferenced = false;
  #streams;
  #isOnline = false;

  constructor(filename, options = {}) {
    super();
    if (options.execArgv) checkArray(options.execArgv, 'options.execArgv');
    let argv = [];
    if (options.argv) {
      checkArray(options.argv, 'options.argv');
      argv = options.argv.map(String);
    }
    if (options.eval || (isUrl(filename) && filename.protocol === 'data:')) {
      throw codedError(
        Error,
        'ERR_METHOD_NOT_IMPLEMENTED',
        'A worker of a compiled program can\'t run source text, only a module of the program',
      );
    }
    if (options.stdin) {
      throw codedError(Error, 'ERR_METHOD_NOT_IMPLEMENTED', 'Workers of compiled programs have no process.stdin');
    }
    const path = pathOf(filename);
    const env = environmentOf(options.env);
    if (options.name) {
      checkString(options.name, 'options.name');
      this.#name = options.name.trim();
    }
    this.#limits = limitsOf(options.resourceLimits);
    // Cloned first, since that may throw.
    const [data, moved] = clone_message({ workerData: options.workerData, environmentData }, options.transferList);
    const [own, other] = [create_mailbox(), create_mailbox()];
    this.#port = createPort(own, other);
    for (const type of ['message', 'messageerror']) this.#port.on(type, (value) => this.emit(type, value));
    this.#port.unref();
    this.#referencePort();
    this.#streams = { stdout: this.#stream(options.stdout), stderr: this.#stream(options.stderr) };
    this.#thread = start_worker(
      path,
      {
        ...data,
        ports: portsToSend(moved),
        path,
        argv,
        env,
        name: this.#name,
        resourceLimits: this.#limits,
        port: [other, own],
      },
      (kind, value) => this.#hear(kind, value),
    );
    this.performance = {
      eventLoopUtilization: (later, earlier) => {
        return utilizationOf(this.#isOnline ? worker_load(this.#thread) : undefined, later, earlier);
      },
    };
    this.ref();
  }

  #stream(isKept) {
    return { isKept: Boolean(isKept), readable: provided('worker/stdio')?.() };
  }

  /** As in Node, the port holds the program up too once something listens to it. */
  #referencePort() {
    this.on('newListener', (type) => {
      if (type === 'message' && this.listenerCount('message') === 0) this.#port?.ref();
    });
    this.on('removeListener', (type) => {
      if (type === 'message' && this.listenerCount('message') === 0) this.#port?.unref();
    });
  }

  #hear(kind, value) {
    if (this.#thread === undefined) return;
    switch (kind) {
      case 'online':
        this.#isOnline = true;
        this.emit('online');
        break;
      case 'error':
        this.emit('error', unpackError(value));
        break;
      case 'exit':
        this.#end(value);
        break;
      default: {
        const { isKept, readable } = this.#streams[kind];
        if (!isKept) process[kind].write(value);
        readable?.push(value);
      }
    }
  }

  #end(code) {
    this.unref();
    this.#thread = undefined;
    this.#isOnline = false;
    this.#port.close();
    this.#port = undefined;
    this.#streams.stdout.readable?.push(null);
    this.#streams.stderr.readable?.push(null);
    this.emit('exit', code);
    this.removeAllListeners();
  }

  postMessage(...args) {
    this.#port?.postMessage(...args);
  }

  terminate() {
    if (this.#thread === undefined) return Promise.resolve();
    this.ref();
    stop_worker(this.#thread);
    // Code that never returns to the event loop can't be stopped, but nobody hears of it any more.
    const patience = setTimeout(() => this.#end(1), PATIENCE);
    return new Promise((done) => {
      this.once('exit', (code) => {
        clearTimeout(patience);
        done(code);
      });
    });
  }

  async [Symbol.asyncDispose]() {
    await this.terminate();
  }

  #reference(isReferenced) {
    if (this.#thread === undefined || this.#isReferenced === isReferenced) return;
    this.#isReferenced = isReferenced;
    keep_running(isReferenced);
  }

  ref() {
    this.#reference(true);
    this.#port?.ref();
  }

  unref() {
    this.#reference(false);
    this.#port?.unref();
  }

  get threadId() {
    return this.#thread ?? -1;
  }

  get threadName() {
    return this.#thread === undefined ? null : this.#name;
  }

  get stdin() {
    return null;
  }

  get stdout() {
    return this.#streams.stdout.readable ?? required('worker/stdio', 'worker.stdout');
  }

  get stderr() {
    return this.#streams.stderr.readable ?? required('worker/stdio', 'worker.stderr');
  }

  get resourceLimits() {
    return this.#thread === undefined ? {} : { ...this.#limits };
  }
}

function receiveMessageOnPort(port) {
  if (isPort(port)) return receiveMessage(port);
  const received = receiveBroadcast(port);
  if (received !== null) return received;
  throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "port" argument must be a MessagePort instance');
}

/** Compiled programs only have one context. */
function moveMessagePortToContext(...args) {
  if (!isPort(args[0])) {
    throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "port" argument must be a MessagePort instance');
  }
  throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'Invalid context argument');
}

function markAsUntransferable(obj) {
  mark(obj, false);
}

function isMarkedAsUntransferable(obj) {
  return is_untransferable(obj);
}

function markAsUncloneable(obj) {
  mark(obj, true);
}

/** Nothing can listen for these: `process` has no events. */
async function postMessageToThread(destination, value, transferList, timeout) {
  if (destination === threadId) {
    throw codedError(Error, 'ERR_WORKER_MESSAGING_SAME_THREAD', 'Cannot sent a message to the same thread');
  }
  throw codedError(Error, 'ERR_WORKER_MESSAGING_FAILED', 'Cannot find the destination thread or listener');
}

export {
  BroadcastChannel, MessageChannel, MessagePort, SHARE_ENV, Worker, getEnvironmentData, isInternalThread, isMainThread,
  isMarkedAsUntransferable, markAsUncloneable, markAsUntransferable, moveMessagePortToContext, parentPort,
  postMessageToThread, receiveMessageOnPort, resourceLimits, setEnvironmentData, threadId, threadName, workerData,
};
export default {
  isInternalThread,
  isMainThread,
  MessagePort,
  MessageChannel,
  markAsUncloneable,
  markAsUntransferable,
  isMarkedAsUntransferable,
  moveMessagePortToContext,
  receiveMessageOnPort,
  resourceLimits,
  postMessageToThread,
  threadId,
  threadName,
  SHARE_ENV,
  Worker,
  parentPort,
  workerData,
  BroadcastChannel,
  setEnvironmentData,
  getEnvironmentData,
};
