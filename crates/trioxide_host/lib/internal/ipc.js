// The channel between a process and the one that started it: messages as lines of JSON, as Node has
// them, so that compiled programs and Node understand each other.
//
// A socket goes along with a message. The next one only goes once the other process says that it has
// the first, and messages in between wait, which keeps their order.

import { EventEmitter } from 'events';
import { checkObject, codedError, invalidArgumentType, systemError } from 'internal/errors';
import { provided } from 'internal/optional';
import { release } from 'native:held';
import { close, open, read_start, reference, take_descriptors, write, write_with } from 'native:tcp';

const kPending = Symbol('kPendingMessages');
/** How many bytes may wait before `send` says to stop. */
const MOST_WAITING = 65536 * 2;
/** How often a socket is sent again that didn't arrive. */
const MOST_RETRIES = 3;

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
  const lists = { received: { __proto__: null }, sent: { __proto__: null } };
  let waiting = 0;
  /** What waits until the other process has the socket that was sent last. */
  let queue = null;
  let unanswered = null;
  let isOpen = true;
  target.channel = control;
  target.connected = true;

  function closeHandle() {
    if (isOpen) close(handle);
    isOpen = false;
  }

  function deliver(event, message, socket) {
    if (event === 'internalMessage' || target.listenerCount('message') > 0) target.emit(event, message, socket);
    else target.channel?.[kPending].push([message, socket]);
  }

  function receive(message, socket) {
    if (!target.channel) return;
    process.nextTick(deliver, isInternal(message) ? 'internalMessage' : 'message', message, socket);
  }

  function dropUnanswered() {
    unanswered.own.close();
    unanswered = null;
  }

  function onAnswer(isReceived) {
    if (unanswered !== null) {
      if (isReceived) dropUnanswered();
      else if (unanswered.retries++ === MOST_RETRIES) {
        dropUnanswered();
        process.emitWarning('Handle did not reach the receiving process correctly', 'SentHandleNotReceivedWarning');
      }
    }
    const next = queue ?? [];
    queue = null;
    if (unanswered !== null) {
      queue = [];
      const { text, own, options, callback } = unanswered;
      transmit(text, own, options, callback);
    }
    for (const args of next) target._send(...args);
    if (!target.connected && target.channel && queue === null) target._disconnect();
  }

  target.on('internalMessage', (message, own) => {
    const { cmd, msg, type } = message;
    if (cmd === 'NODE_HANDLE_ACK' || cmd === 'NODE_HANDLE_NACK') onAnswer(cmd === 'NODE_HANDLE_ACK');
    if (cmd !== 'NODE_HANDLE' || !target.channel) return;
    if (own === undefined) {
      target._send({ cmd: 'NODE_HANDLE_NACK' }, null, true);
      return;
    }
    target._send({ cmd: 'NODE_HANDLE_ACK' }, null, true);
    const emit = (socket) => receive(msg, socket);
    const parts = provided('ipc/handles');
    if (parts === undefined) {
      release(own);
      emit(undefined);
    } else {
      const native = new parts.NativeHandle(own, type.startsWith('dgram.'));
      parts.kinds[type].receive(message, native, emit, target, lists);
    }
  });

  let decoder = new TextDecoder();
  let rest = '';
  let received;
  take_descriptors(handle);
  read_start(handle, (data, ...held) => {
    // At most one comes at a time, with the first byte of its message.
    if (held.length > 0) [received] = held;
    if (data === undefined || Array.isArray(data)) {
      const isStuck = queue !== null && !target.connected;
      queue = null;
      if (target.connected) target.disconnect();
      else if (isStuck) target._disconnect();
      closeHandle();
      target.channel = null;
      closed();
      return;
    }
    const lines = (rest + decoder.decode(data, { stream: true })).split('\n');
    rest = lines.pop();
    for (const line of lines) {
      const message = JSON.parse(line);
      if (isInternal(message) && message.cmd === 'NODE_HANDLE') {
        receive(message, received);
        received = undefined;
      } else receive(message, undefined);
    }
  });

  // What came before anything listened.
  target.on('newListener', () => {
    process.nextTick(() => {
      if (!target.channel || target.listenerCount('message') === 0) return;
      const messages = target.channel[kPending];
      target.channel[kPending] = [];
      for (const args of messages) target.emit('message', ...args);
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
    if (typeof options === 'boolean') options = { swallowErrors: options };
    let own;
    let type;
    if (sent) {
      const parts = provided('ipc/handles');
      if (parts === undefined) throw codedError(TypeError, 'ERR_INVALID_HANDLE_TYPE', 'This handle type cannot be sent');
      type = parts.kindOf(sent);
      if (queue !== null) {
        queue.push([message, sent, options, callback]);
        return queue.length === 1;
      }
      const wrapped = { cmd: 'NODE_HANDLE', type, msg: message };
      own = parts.kinds[type].hold(sent, wrapped, options, target, lists);
      // It was sent before, or closed.
      if (own !== undefined) message = wrapped;
    } else if (queue !== null && !/^NODE_HANDLE_N?ACK$/.test(message?.cmd)) {
      queue.push([message, null, options, callback]);
      return queue.length === 1;
    }
    const text = `${JSON.stringify(message)}\n`;
    if (own !== undefined) queue = [];
    const hasRoom = transmit(text, own, options, callback);
    // The others still belong to who sent them.
    if (type === 'net.Socket' && own !== undefined && !options.keepOpen) {
      unanswered = { text, own, options, callback, retries: 0 };
    } else if (type !== undefined && !type.endsWith('.Native')) own?.close();
    return hasRoom;
  };

  function transmit(text, own, options, callback) {
    const isCalled = typeof callback === 'function';
    let isDone = false;
    const written = (failure) => {
      if (!isDone) {
        waiting -= text.length;
        control.unrefCounted();
      }
      if (failure === undefined || !target.connected) {
        if (isCalled) callback(null);
      } else if (!options.swallowErrors) {
        const error = systemError(failure, 'write');
        if (isCalled) callback(error);
        else target.emit('error', error);
      }
    };
    const chunks = [text, 'utf8'];
    const done = own === undefined ? write(handle, chunks, written) : write_with(handle, chunks, own.id, written);
    if (done) {
      isDone = true;
      if (isCalled) process.nextTick(callback, null);
    } else {
      waiting += text.length;
      control.refCounted();
    }
    return waiting < MOST_WAITING;
  }

  target.disconnect = function disconnect() {
    if (!this.connected) {
      this.emit('error', codedError(Error, 'ERR_IPC_DISCONNECTED', 'IPC channel is already disconnected'));
      return;
    }
    this.connected = false;
    if (queue === null) this._disconnect();
  };

  target._disconnect = function _disconnect() {
    this.channel = null;
    if (unanswered !== null) dropUnanswered();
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
