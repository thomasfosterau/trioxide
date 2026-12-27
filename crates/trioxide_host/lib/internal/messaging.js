// Message ports (https://html.spec.whatwg.org/multipage/web-messaging.html), as Node has them: a
// port is an EventTarget with the methods of an emitter too. What is sent is cloned at once, and
// waits for the event loop. Only a port that moves to another thread needs more than that.

import { checkString, codedError, outOfRange } from 'internal/errors';
import { provide } from 'internal/optional';
import { CLOSE, RemoteEnd, prepareToLeave } from 'internal/remote';
import { Queue, custom, defineGlobals } from 'internal/streams/common';
import { MessageEvent, setPortCheck } from 'internal/websocket/events';
import {
  add_value_listener, clone_message, dispatch_value, event_handler, keep_running, listener_count, listener_types,
  needs_event, observe_listeners, queue_closing, queue_message, remove_listeners, set_event_handler,
} from 'native:messaging';
import { set_clone_steps } from 'native:util';

const nothing = () => {};
/** The ports that objects of other classes read or write, which move to another thread with them */
const portsWithin = new WeakMap();

/** One end of a channel, which can move from port to port. */
class End {
  messages = new Queue();
  /** The ends that get what is sent from this one */
  peers = new Set();
  /** The handle that messages are for, until it closes */
  handle;

  push(message) {
    if (this.handle === undefined) return;
    this.messages.push(message, 0);
    this.handle.wake();
  }
}

/** What receives messages for something the program has. */
export class Handle {
  end;
  isClosed = false;
  isReferenced = false;
  #isClosing = false;
  #isReceiving = false;
  /** Whether it is between messages that were there at the same time */
  #isBusy = false;
  #receive;
  #onClosed;
  #onError;

  constructor(receive, onClosed, onError, end = new End()) {
    this.end = end;
    end.handle = this;
    this.#receive = receive;
    this.#onClosed = onClosed;
    this.#onError = onError;
  }

  get isOpen() {
    return !this.#isClosing;
  }

  /** Takes over the end of another handle, which closes. */
  take(other) {
    this.end = other.end;
    this.end.handle = this;
    other.end = undefined;
    other.close();
    this.wake();
  }

  /** A task for each message: one that comes while the handle is stopped has none until it starts. */
  wake() {
    if (this.#isReceiving || this.end.messages.peek() === CLOSE) queue_message(() => this.deliver());
  }

  deliver() {
    const messages = this.end?.messages;
    if (messages === undefined || messages.length === 0) return;
    if (messages.peek() === CLOSE) this.close();
    else if (this.#isReceiving) {
      let message;
      let error;
      try {
        message = messages.shift();
      } catch (reason) {
        // Another thread sent something that this one can't have.
        error = reason;
      }
      this.#isBusy = messages.length > 0;
      if (message === undefined) this.#onError(error);
      else this.#receive(message);
      if (!this.#isReceiving && this.end?.messages.peek() === CLOSE) this.wake();
    }
  }

  start() {
    if (this.#isClosing || this.#isReceiving) return;
    this.#isReceiving = true;
    for (let count = this.end.messages.length; count > 0; count--) this.wake();
  }

  stop() {
    this.#isReceiving = false;
  }

  /** Whether the handle keeps the program running */
  reference(isReferenced) {
    if (this.#isClosing || this.isReferenced === isReferenced) return;
    this.isReferenced = isReferenced;
    keep_running(isReferenced);
  }

  /** Lets another thread have the end, by its numbers. */
  leave() {
    const { end } = this;
    this.end = undefined;
    end.handle = undefined;
    return end.leave();
  }

  #detach() {
    if (this.end === undefined) return;
    this.end.handle = undefined;
    if (this.end instanceof RemoteEnd) this.end.close();
    this.end = undefined;
  }

  close() {
    if (this.#isClosing) return;
    this.reference(false);
    this.#isClosing = true;
    const { end } = this;
    // As in Node, the messages of this turn still arrive if one of them closes the port.
    if (!this.#isBusy) this.#detach();
    queue_closing(() => {
      this.isClosed = true;
      this.#detach();
      this.#onClosed();
      if (end === undefined) return;
      for (const peer of end.peers) {
        peer.peers.delete(end);
        peer.push(CLOSE);
      }
    });
  }
}

function checkCount(value, name) {
  if (typeof value !== 'number' || !(value >= 0)) throw outOfRange(name, '>= 0', value);
}

class NodeEventTarget extends EventTarget {
  static defaultMaxListeners = 10;
  #most = NodeEventTarget.defaultMaxListeners;

  setMaxListeners(n) {
    checkCount(n, 'setMaxListeners');
    this.#most = n;
  }

  getMaxListeners() {
    return this.#most;
  }

  eventNames() {
    return listener_types(this);
  }

  listenerCount(type) {
    return listener_count(this, String(type));
  }

  off(type, listener, options) {
    this.removeEventListener(type, listener, options);
    return this;
  }

  removeListener(type, listener, options) {
    this.removeEventListener(type, listener, options);
    return this;
  }

  on(type, listener) {
    add_value_listener(this, type, listener, false);
    return this;
  }

  addListener(type, listener) {
    add_value_listener(this, type, listener, false);
    return this;
  }

  emit(type, arg) {
    checkString(type, 'type');
    const hadListeners = listener_count(this, type) > 0;
    emitValue(this, type, arg, () => (
      type === 'message' || type === 'messageerror'
        ? new MessageEvent(type, { data: arg })
        : new CustomEvent(type, { detail: arg })
    ));
    return hadListeners;
  }

  once(type, listener) {
    add_value_listener(this, type, listener, true);
    return this;
  }

  removeAllListeners(type) {
    remove_listeners(this, type === undefined ? undefined : String(type));
    return this;
  }
}
for (const name of Object.getOwnPropertyNames(NodeEventTarget.prototype)) {
  if (name !== 'constructor') Object.defineProperty(NodeEventTarget.prototype, name, { enumerable: true });
}

/** Only makes the event if a listener wants one, rather than the value. */
function emitValue(target, type, value, createEvent) {
  dispatch_value(target, type, value, needs_event(target, type) ? createEvent() : undefined);
}

class MessagePortCloseEvent extends Event {
  constructor() {
    super('close');
  }
}

let handleOf;

class Port extends NodeEventTarget {
  #handle;

  static {
    handleOf = (value) => (value !== null && typeof value === 'object' && #handle in value ? value.#handle : undefined);
  }

  constructor(end) {
    super();
    const handle = new Handle(
      ({ value, ports }) => emitValue(this, 'message', value, () => new MessageEvent('message', { data: value, ports })),
      () => this.dispatchEvent(new MessagePortCloseEvent()),
      (error) => emitValue(this, 'messageerror', error, () => new MessageEvent('messageerror', { data: error })),
      end,
    );
    this.#handle = handle;
    // Node has these two, which count as listeners.
    this.on('newListener', nothing);
    this.on('removeListener', nothing);
    observe_listeners(this, (type, count, isAdded) => {
      if (type !== 'message') return;
      if (count === 0) {
        handle.stop();
        handle.reference(false);
      } else if (isAdded && count === 1) {
        handle.reference(true);
        handle.start();
      }
    });
  }

  postMessage(...args) {
    const handle = check(this);
    if (args.length === 0) throw codedError(TypeError, 'ERR_MISSING_ARGS', 'Not enough arguments to MessagePort.postMessage');
    const transfer = toTransferList(args[1]);
    const peers = handle.isOpen ? [...handle.end.peers] : [];
    const isPeer = (end) => peers.some((peer) => peer === end || (end instanceof RemoteEnd && peer.mailbox === end.mailbox));
    const isLost = transfer.some((it) => isPeer(handleOf(it)?.end));
    const [value, moved] = clone_message(args[0], transfer, this);
    if (!handle.isOpen) return undefined;
    const ports = moved.filter(isPort);
    const handles = moved.flatMap(handlesOf);
    if (isLost) {
      process.stderr.write(
        `(node:${process.pid}) Warning: The target port was posted to itself, and the communication channel was lost\n`,
      );
      for (const it of handles) it.close();
      return true;
    }
    for (const peer of peers) peer.push({ value, ports, handles });
    return true;
  }

  start() {
    check(this).start();
  }

  ref() {
    check(this).reference(true);
  }

  unref() {
    check(this).reference(false);
  }

  hasRef() {
    return check(this).isReferenced;
  }

  get onmessage() {
    return event_handler(this, 'message');
  }

  set onmessage(value) {
    set_event_handler(this, 'message', value);
  }

  get onmessageerror() {
    return event_handler(this, 'messageerror');
  }

  set onmessageerror(value) {
    set_event_handler(this, 'messageerror', value);
  }

  close(callback) {
    const handle = check(this);
    if (typeof callback === 'function') this.once('close', callback);
    handle.close();
  }

  [custom]() {
    const handle = handleOf(this);
    if (handle === undefined) return this;
    const state = handle.isClosed ? { active: false } : { active: true, refed: handle.isReferenced };
    return Object.assign(Object.create(Port.prototype), state, this);
  }
}

function check(value) {
  const handle = handleOf(value);
  if (handle === undefined) throw new TypeError('Illegal invocation');
  return handle;
}

function toTransferList(options) {
  if (options == null) return [];
  if (typeof options !== 'object' && typeof options !== 'function') throw notIterable('transferList');
  if (typeof options[Symbol.iterator] === 'function') return [...options];
  const { transfer } = options;
  if (transfer === undefined) return [];
  if (transfer === null || typeof transfer !== 'object' || typeof transfer[Symbol.iterator] !== 'function') {
    throw notIterable('options.transfer');
  }
  return [...transfer];
}

function notIterable(name) {
  return codedError(TypeError, 'ERR_INVALID_ARG_TYPE', `Optional ${name} argument must be an iterable`);
}

/** Programs only get ports from channels. */
export function MessagePort() {
  throw codedError(TypeError, 'ERR_CONSTRUCT_CALL_INVALID', 'Constructor cannot be called');
}
Object.setPrototypeOf(MessagePort, NodeEventTarget);
MessagePort.prototype = Port.prototype;
Object.defineProperty(Port.prototype, 'constructor', { value: MessagePort });
for (const name of ['postMessage', 'start', 'ref', 'unref', 'hasRef', 'onmessage', 'onmessageerror', 'close']) {
  Object.defineProperty(Port.prototype, name, { enumerable: true });
}
Object.defineProperty(Port.prototype, custom, { writable: false, configurable: false });

setPortCheck((value) => isPort(value));
set_clone_steps(Port.prototype, {
  name: 'MessagePort',
  transfer(port) {
    const handle = handleOf(port);
    if (handle === undefined) return undefined;
    if (!handle.isOpen) {
      throw new DOMException('MessagePort in transfer list is already detached', 'DataCloneError');
    }
    return new Port();
  },
  move(port, copy) {
    handleOf(copy).take(handleOf(port));
  },
  send: (port) => handleOf(port).leave(),
  receive: ([mailbox, peer]) => createPort(mailbox, peer),
});

const handlesOf = (it) => (isPort(it) ? [handleOf(it)] : (portsWithin.get(it) ?? []).map(handleOf));

/** Says that an object that can be transferred needs these ports. */
export function setPortsWithin(object, ports) {
  portsWithin.set(object, ports);
}

/** The ports among what was transferred. After this, all of it can be sent to another thread. */
export function portsToSend(moved) {
  prepareToLeave(moved.flatMap(handlesOf));
  return moved.filter(isPort);
}

/** A port that reads one mailbox and writes to another. */
export function createPort(mailbox, peer) {
  return new Port(new RemoteEnd(mailbox, peer));
}

/** The next message for a port, or `undefined`. */
export function receiveMessage(port) {
  const messages = handleOf(port)?.end?.messages;
  if (messages === undefined || messages.length === 0 || messages.peek() === CLOSE) return undefined;
  return { message: messages.shift().value };
}

export const isPort = (value) => handleOf(value) !== undefined;

export function MessageChannel() {
  if (new.target === undefined) {
    throw codedError(TypeError, 'ERR_CONSTRUCT_CALL_REQUIRED', 'Cannot call constructor without `new`');
  }
  this.port1 = new Port();
  this.port2 = new Port();
  const [first, second] = [handleOf(this.port1).end, handleOf(this.port2).end];
  first.peers.add(second);
  second.peers.add(first);
}

defineGlobals({ MessageChannel, MessagePort });

provide('messaging/channel', { MessageChannel, setPortsWithin });
