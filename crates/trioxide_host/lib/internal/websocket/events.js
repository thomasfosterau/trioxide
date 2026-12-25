// The events of WebSocket (https://websockets.spec.whatwg.org), and `MessageEvent` of HTML, which is
// a global.

import {
  failure, illegalInvocation, requireArguments, show, toDOMString, toDictionary, toSequence, toUSVString,
  toUnsignedLong, toUnsignedShort,
} from 'internal/fetch/webidl';
import { defineClone, defineGlobals, defineInterface } from 'internal/streams/common';

const any = (value) => value;

// Only programs with message ports have what tells them apart.
let isPort = () => false;
export function setPortCheck(check) {
  isPort = check;
}

function toPort(value, prefix, argument) {
  if (isPort(value)) return value;
  throw failure(prefix, `Expected ${argument} ("${show(value)}") to be an instance of MessagePort.`);
}
const toPorts = toSequence(toPort);

const BASE = ['bubbles', 'cancelable', 'composed'].map((key) => [key, [Boolean, undefined, false]]);
const toMessageInit = toDictionary([
  ...BASE,
  ['data', [any, undefined, null]],
  ['origin', [toUSVString, undefined, '']],
  ['lastEventId', [toDOMString, undefined, '']],
  ['source', [(value, ...names) => (value === null ? null : toPort(value, ...names)), undefined, null]],
  // A new list for each event
  ['ports', [(value, ...names) => (value === null ? [] : toPorts(value, ...names)), undefined, []]],
]);
const toCloseInit = toDictionary([
  ...BASE,
  ['wasClean', [Boolean, undefined, false]],
  ['code', [toUnsignedShort, undefined, 0]],
  ['reason', [toUSVString, undefined, '']],
]);
const toErrorInit = toDictionary([
  ...BASE,
  ['message', [toDOMString, undefined, '']],
  ['filename', [toUSVString, undefined, '']],
  ['lineno', [toUnsignedLong, undefined, 0]],
  ['colno', [toUnsignedLong, undefined, 0]],
  ['error', [any]],
]);

export class MessageEvent extends Event {
  #init;

  constructor(type, eventInitDict = {}) {
    const prefix = 'MessageEvent constructor';
    requireArguments(arguments.length, 1, prefix);
    const own = toDOMString(type, prefix, 'type');
    const init = toMessageInit(eventInitDict, prefix, 'eventInitDict');
    super(own, init);
    this.#init = init;
    if (init.ports !== undefined) Object.freeze(init.ports);
  }

  static #of(event) {
    if (event === null || typeof event !== 'object' || !(#init in event)) throw illegalInvocation();
    return event.#init;
  }

  get data() {
    return MessageEvent.#of(this).data;
  }

  get origin() {
    return MessageEvent.#of(this).origin;
  }

  get lastEventId() {
    return MessageEvent.#of(this).lastEventId;
  }

  get source() {
    return MessageEvent.#of(this).source;
  }

  get ports() {
    return MessageEvent.#of(this).ports;
  }

  // As in undici, this makes another event.
  initMessageEvent(
    type, bubbles = false, cancelable = false, data = null, origin = '', lastEventId = '', source = null, ports = [],
  ) {
    MessageEvent.#of(this);
    requireArguments(arguments.length, 1, 'MessageEvent.initMessageEvent');
    return new MessageEvent(type, { bubbles, cancelable, data, origin, lastEventId, source, ports });
  }
}
defineInterface(MessageEvent, ['data', 'origin', 'lastEventId', 'source', 'ports', 'initMessageEvent']);
defineClone(MessageEvent, null);

export class CloseEvent extends Event {
  #init;

  constructor(type, eventInitDict = {}) {
    const prefix = 'CloseEvent constructor';
    requireArguments(arguments.length, 1, prefix);
    const own = toDOMString(type, prefix, 'type');
    const init = toCloseInit(eventInitDict, prefix, 'eventInitDict');
    super(own, init);
    this.#init = init;
  }

  static #of(event) {
    if (event === null || typeof event !== 'object' || !(#init in event)) throw illegalInvocation();
    return event.#init;
  }

  get wasClean() {
    return CloseEvent.#of(this).wasClean;
  }

  get code() {
    return CloseEvent.#of(this).code;
  }

  get reason() {
    return CloseEvent.#of(this).reason;
  }
}
defineInterface(CloseEvent, ['wasClean', 'code', 'reason']);
defineClone(CloseEvent, null);

export class ErrorEvent extends Event {
  #init;

  constructor(type, eventInitDict = {}) {
    const prefix = 'ErrorEvent constructor';
    requireArguments(arguments.length, 1, prefix);
    const own = toDOMString(type, prefix, 'type');
    const init = toErrorInit(eventInitDict, prefix, 'eventInitDict');
    super(own, init);
    this.#init = init;
  }

  static #of(event) {
    if (event === null || typeof event !== 'object' || !(#init in event)) throw illegalInvocation();
    return event.#init;
  }

  get message() {
    return ErrorEvent.#of(this).message;
  }

  get filename() {
    return ErrorEvent.#of(this).filename;
  }

  get lineno() {
    return ErrorEvent.#of(this).lineno;
  }

  get colno() {
    return ErrorEvent.#of(this).colno;
  }

  get error() {
    return ErrorEvent.#of(this).error;
  }
}
defineInterface(ErrorEvent, ['message', 'filename', 'lineno', 'colno', 'error']);
defineClone(ErrorEvent, null);

defineGlobals({ MessageEvent });
