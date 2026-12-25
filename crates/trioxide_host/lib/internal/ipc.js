// The channel between a process and the one that started it: messages as lines of JSON.

import { EventEmitter } from 'events';
import { checkObject, codedError, invalidArgumentType, systemError } from 'internal/errors';
import { close, open, read_start, reference, write } from 'native:tcp';

const kPending = Symbol('kPendingMessages');
/** How many bytes may wait before `send` says to stop. */
const MOST_WAITING = 65536 * 2;

/** `channel` of either process. */
class Control extends EventEmitter {
  #handle;
  #count = 0;
  #isExplicit = false;
  constructor(handle) {
    super();
    this.#handle = handle;
    this[kPending] = [];
  }
  refCounted() {
    if (++this.#count === 1 && !this.#isExplicit) reference(this.#handle, true);
  }
  unrefCounted() {
    if (--this.#count === 0 && !this.#isExplicit) {
      reference(this.#handle, false);
      this.emit('unref');
    }
  }
  ref() {
    this.#isExplicit = true;
    reference(this.#handle, true);
  }
  unref() {
    this.#isExplicit = true;
    reference(this.#handle, false);
  }
}

const isInternal = (message) =>
  message !== null && typeof message === 'object' && typeof message.cmd === 'string' && /^NODE_./.test(message.cmd);

/** Gives `target`, a child or `process`, the channel of a descriptor. */
export function setUpChannel(target, descriptor, closed = () => {}) {
  const handle = open(descriptor);
  const control = new Control(handle);
  let waiting = 0;
  let isOpen = true;
  target.channel = control;
  target.connected = true;

  function closeHandle() {
    if (isOpen) close(handle);
    isOpen = false;
  }

  function deliver(event, message) {
    if (event === 'internalMessage' || target.listenerCount('message') > 0) target.emit(event, message, undefined);
    else target.channel?.[kPending].push(message);
  }

  let decoder = new TextDecoder();
  let rest = '';
  read_start(handle, (data) => {
    if (data === undefined || Array.isArray(data)) {
      if (target.connected) target.disconnect();
      closeHandle();
      target.channel = null;
      closed();
      return;
    }
    const lines = (rest + decoder.decode(data, { stream: true })).split('\n');
    rest = lines.pop();
    for (const line of lines) {
      const message = JSON.parse(line);
      if (target.channel) process.nextTick(deliver, isInternal(message) ? 'internalMessage' : 'message', message);
    }
  });

  // What came before anything listened.
  target.on('newListener', () => {
    process.nextTick(() => {
      if (!target.channel || target.listenerCount('message') === 0) return;
      const messages = target.channel[kPending];
      target.channel[kPending] = [];
      for (const message of messages) target.emit('message', message, undefined);
    });
  });

  target.send = function send(message, sent, options, callback) {
    if (typeof sent === 'function') {
      callback = sent;
      sent = undefined;
      options = undefined;
    } else if (typeof options === 'function') {
      callback = options;
      options = undefined;
    } else if (options !== undefined) checkObject(options, 'options');
    if (this.connected) return this._send(message, sent, { swallowErrors: false, ...options }, callback);
    const error = codedError(Error, 'ERR_IPC_CHANNEL_CLOSED', 'Channel closed');
    if (typeof callback === 'function') process.nextTick(callback, error);
    else process.nextTick(() => this.emit('error', error));
    return false;
  };

  target._send = function _send(message, sent, options, callback) {
    if (message === undefined) {
      throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "message" argument must be specified');
    }
    if (!['string', 'object', 'number', 'boolean'].includes(typeof message)) {
      throw invalidArgumentType('message', 'one of type string, object, number, or boolean', message);
    }
    if (sent) throw codedError(TypeError, 'ERR_INVALID_HANDLE_TYPE', 'This handle type cannot be sent');
    const text = `${JSON.stringify(message)}\n`;
    const isCalled = typeof callback === 'function';
    let isDone = false;
    const done = write(handle, [text, 'utf8'], (failure) => {
      if (!isDone) {
        waiting -= text.length;
        control.unrefCounted();
      }
      if (failure === undefined || !target.connected) {
        if (isCalled) callback(null);
      } else if (!options.swallowErrors) {
        const error = systemError(failure, 'write');
        if (isCalled) callback(error);
        else this.emit('error', error);
      }
    });
    if (done) {
      isDone = true;
      if (isCalled) process.nextTick(callback, null);
    } else {
      waiting += text.length;
      control.refCounted();
    }
    return waiting < MOST_WAITING;
  };

  target.disconnect = function disconnect() {
    if (!this.connected) {
      this.emit('error', codedError(Error, 'ERR_IPC_DISCONNECTED', 'IPC channel is already disconnected'));
      return;
    }
    this.connected = false;
    this._disconnect();
  };

  target._disconnect = function _disconnect() {
    this.channel = null;
    process.nextTick(() => {
      // What was sent before still arrives.
      const finish = () => {
        closeHandle();
        target.emit('disconnect');
      };
      if (waiting === 0) finish();
      else control.once('unref', finish);
    });
  };
  return control;
}
