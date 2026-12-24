// Message ports whose other end is on another thread. What waits for such a port is in a mailbox,
// which all threads can reach by its number.

import {
  close_mailbox, count_messages, create_mailbox, is_closed_next, leave_mailbox, open_mailbox, post_closed, post_message,
  take_message,
} from 'native:mailbox';

/** What waits after the last message for a port whose other end was closed */
export const CLOSE = Symbol('close');

/** Where an end on this thread sends its messages. */
class RemotePeer {
  /** Ends know each other, but this one doesn't need to. */
  peers = new Set();

  constructor(mailbox) {
    this.mailbox = mailbox;
  }

  push(message) {
    if (message === CLOSE) {
      post_closed(this.mailbox);
      return;
    }
    const { value, ports, handles } = message;
    post_message(this.mailbox, [value, ports], prepareToLeave(handles));
  }
}

/** An end whose messages come from a mailbox. It is their queue too. */
export class RemoteEnd {
  handle;

  constructor(mailbox = create_mailbox(), peer = undefined) {
    this.mailbox = mailbox;
    this.peer = peer;
    this.peers = new Set(peer === undefined ? [] : [new RemotePeer(peer)]);
    open_mailbox(mailbox, peer, () => this.handle?.deliver());
  }

  get messages() {
    return this;
  }

  get length() {
    return count_messages(this.mailbox);
  }

  peek() {
    return is_closed_next(this.mailbox) ? CLOSE : undefined;
  }

  shift() {
    const [value, ports] = take_message(this.mailbox);
    return { value, ports };
  }

  /** Lets another thread have it, by these two numbers. */
  leave() {
    leave_mailbox(this.mailbox);
    return [this.mailbox, this.peer];
  }

  close() {
    close_mailbox(this.mailbox);
  }
}

function moveMessages({ messages }, mailbox) {
  const target = new RemotePeer(mailbox);
  while (messages.length > 0) target.push(messages.shift());
}

/** Lets the ends of these handles be sent, and returns the numbers of their mailboxes and peers. */
export function prepareToLeave(handles) {
  return handles.flatMap((handle) => {
    if (handle.end === undefined) return [];
    handle.end = toRemote(handle.end);
    return [handle.end.mailbox, handle.end.peer];
  });
}

/** Gives a channel between two ends on this thread mailboxes, for one of them to leave. */
function toRemote(end) {
  if (end instanceof RemoteEnd) return end;
  const own = create_mailbox();
  const other = create_mailbox();
  moveMessages(end, own);
  const [peer] = end.peers;
  if (peer === undefined) {
    close_mailbox(other);
  } else {
    moveMessages(peer, other);
    const { handle } = peer;
    peer.handle = undefined;
    handle.end = new RemoteEnd(other, own);
    handle.end.handle = handle;
  }
  return new RemoteEnd(own, other);
}
