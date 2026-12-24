// `BroadcastChannel` (https://html.spec.whatwg.org/multipage/web-messaging.html), between the
// channels of the program. If that can have other threads, all of them have mailboxes.

import { codedError } from 'internal/errors';
import { Handle } from 'internal/messaging';
import { CLOSE, RemoteEnd } from 'internal/remote';
import { custom, defineGlobals, invalidThis } from 'internal/streams/common';
import { MessageEvent } from 'internal/websocket/events';
import { broadcast, has_threads, join_group, leave_group } from 'native:mailbox';
import { clone_message, event_handler, set_event_handler } from 'native:messaging';
import { inspect } from 'native:util';

/** The ends of the open channels with each name */
const groups = new Map();

function missing(name) {
  return codedError(TypeError, 'ERR_MISSING_ARGS', `The "${name}" argument must be specified`);
}

let handleOf;

export class BroadcastChannel extends EventTarget {
  #name;
  /** `undefined` once closed */
  #handle;

  static {
    handleOf = (value) => (value !== null && typeof value === 'object' && #handle in value ? value.#handle : undefined);
  }

  constructor(name) {
    if (arguments.length === 0) throw missing('name');
    super();
    const own = `${name}`;
    this.#name = own;
    this.#handle = new Handle(
      ({ value }) => this.dispatchEvent(new MessageEvent('message', { data: value })),
      () => {},
      (error) => this.dispatchEvent(new MessageEvent('messageerror', { data: error })),
      has_threads() ? new RemoteEnd() : undefined,
    );
    const { end } = this.#handle;
    if (end instanceof RemoteEnd) {
      join_group(own, end.mailbox);
    } else {
      if (!groups.has(own)) groups.set(own, new Set());
      groups.get(own).add(end);
    }
    this.#handle.reference(true);
    this.#handle.start();
  }

  static #check(value) {
    if (value === null || typeof value !== 'object' || !(#name in value)) throw invalidThis('BroadcastChannel');
    return value;
  }

  [custom](depth, options) {
    const channel = BroadcastChannel.#check(this);
    if (depth < 0) return 'BroadcastChannel';
    const shown = { name: channel.#name, active: channel.#handle !== undefined };
    return `BroadcastChannel ${inspect(shown, { ...options, depth: options.depth == null ? null : options.depth - 1 })}`;
  }

  get name() {
    return BroadcastChannel.#check(this).#name;
  }

  close() {
    const channel = BroadcastChannel.#check(this);
    const handle = channel.#handle;
    if (handle === undefined) return;
    channel.#handle = undefined;
    if (handle.end instanceof RemoteEnd) {
      leave_group(channel.#name, handle.end.mailbox);
    } else {
      const group = groups.get(channel.#name);
      group.delete(handle.end);
      if (group.size === 0) groups.delete(channel.#name);
    }
    handle.stop();
    handle.close();
  }

  postMessage(message) {
    const channel = BroadcastChannel.#check(this);
    if (arguments.length === 0) throw missing('message');
    if (channel.#handle === undefined) throw new DOMException('BroadcastChannel is closed.', 'InvalidStateError');
    let [copy] = clone_message(message);
    const own = channel.#handle.end;
    if (own instanceof RemoteEnd) {
      broadcast(own.mailbox, [copy, []], [], channel.#name);
      return;
    }
    let isTaken = false;
    for (const end of groups.get(channel.#name)) {
      if (end === own) continue;
      if (isTaken) [copy] = clone_message(copy);
      end.push({ value: copy });
      isTaken = true;
    }
  }

  ref() {
    const channel = BroadcastChannel.#check(this);
    channel.#handle?.reference(true);
    return this;
  }

  unref() {
    const channel = BroadcastChannel.#check(this);
    channel.#handle?.reference(false);
    return this;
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
}
for (const name of ['name', 'close', 'postMessage', 'onmessage', 'onmessageerror']) {
  Object.defineProperty(BroadcastChannel.prototype, name, { enumerable: true });
}

/** The next message for a channel, or `undefined`. `null` for anything else. */
export function receiveBroadcast(value) {
  if (!(value instanceof BroadcastChannel)) return null;
  const messages = handleOf(value)?.end?.messages;
  if (messages === undefined || messages.length === 0 || messages.peek() === CLOSE) return undefined;
  return { message: messages.shift().value };
}

defineGlobals({ BroadcastChannel });
