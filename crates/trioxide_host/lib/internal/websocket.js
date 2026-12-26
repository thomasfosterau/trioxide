// `WebSocket` (https://websockets.spec.whatwg.org), a client of RFC 6455. What programs see of it is
// what undici's shows, down to the messages.

import { connect as connectTcp } from 'net';
import { Blob } from 'internal/blob';
import { HeaderList, HeadersState, fill, toHeadersInit } from 'internal/fetch/headers';
import {
  illegalInvocation, isObject, requireArguments, toClampedShort, toDOMString, toDictionary, toSequence, toUSVString,
} from 'internal/fetch/webidl';
import { provide } from 'internal/optional';
import { defineGlobals, defineInterface } from 'internal/streams/common';
import { connect as connectTls } from 'internal/tls/client';
import { CloseEvent, ErrorEvent, MessageEvent } from 'internal/websocket/events';
import { client_parser } from 'native:http';
import { frame, handshake, inflater } from 'native:websocket';

const { clearTimeout, setTimeout } = globalThis;

const CONNECT_TIMEOUT = 10_000;
const HEADERS_TIMEOUT = 300_000;
const MAX_FRAGMENTS = 131_072;
const MAX_SIZE = 128 * 1024 * 1024;

const [CONNECTING, OPEN, CLOSING, CLOSED] = [0, 1, 2, 3];
const [CONTINUATION, TEXT, BINARY, CLOSE, PING, PONG] = [0, 1, 2, 8, 9, 10];
const isControl = (opcode) => opcode >= CLOSE;

const decoder = new TextDecoder('utf-8', { fatal: true });
const syntaxError = (message) => new DOMException(message, 'SyntaxError');

const toProtocols = (value, prefix, argument) => (
  isObject(value) && Symbol.iterator in value
    ? toSequence(toDOMString)(value, prefix, argument)
    : [toDOMString(value, prefix, argument)]
);
const toInit = toDictionary([
  ['protocols', [toProtocols, undefined, []]],
  ['headers', [(value, ...names) => (value === null ? undefined : toHeadersInit(value, ...names))]],
]);

function checkedUrl(text) {
  let url;
  try {
    url = new URL(text);
  } catch ({ message }) {
    throw syntaxError(`TypeError: ${message}`);
  }
  if (url.protocol === 'http:') url.protocol = 'ws:';
  else if (url.protocol === 'https:') url.protocol = 'wss:';
  if (url.protocol !== 'ws:' && url.protocol !== 'wss:') {
    throw syntaxError(`Expected a ws: or wss: protocol, got ${url.protocol}`);
  }
  if (url.hash || url.href.endsWith('#')) throw syntaxError('Got fragment');
  return url;
}

function checkProtocols(protocols) {
  const isUnique = new Set(protocols.map((it) => it.toLowerCase())).size === protocols.length;
  if (!isUnique || !protocols.every((it) => /^[!#$%&'*+\-.^_`|~A-Za-z0-9]+$/.test(it))) {
    throw syntaxError('Invalid Sec-WebSocket-Protocol value');
  }
}

const isStatusCode = (code) => (
  (code >= 1000 && code < 1015 && code !== 1004 && code !== 1005 && code !== 1006) || (code >= 3000 && code <= 4999)
);

/** The extensions that a server chose, with their parameters among them, by name. */
function readExtensions(text) {
  return new Map(text.split(';').map((it) => {
    const [name, value = ''] = it.split('=');
    return [name.trimStart(), value.trimEnd()];
  }));
}

/** What a `WebSocket` is: the connection and what came of it so far. */
class Connection {
  /** What the program has */
  #object;
  #protocols;
  #socket;
  #timer;
  #accept;
  /** What reads the response, until there is one */
  #parse;
  /** What arrived and wasn't read */
  #chunks = [];
  #size = 0;
  /** The frame whose data is still to come */
  #frame;
  /** The data of a message in several frames, or `undefined` outside of one */
  #fragments;
  #fragmentsSize = 0;
  #inflate;
  #isStopped = false;
  #hasSentClose = false;
  #hasReceivedClose = false;
  /** The code and the reason that the server closed the connection with */
  #reason;
  /** What waits for a blob to be read */
  #queue = [];
  #isSending = false;

  state = CONNECTING;
  protocol = '';
  extensions = '';
  binaryType = 'blob';
  bufferedAmount = 0;
  handlers = { __proto__: null };

  constructor(object, url, protocols, headers) {
    this.#object = object;
    this.url = url;
    this.#protocols = protocols;
    const isSecure = url.protocol === 'wss:';
    const host = url.hostname.replace(/^\[|\]$/g, '');
    const port = Number(url.port || (isSecure ? 443 : 80));
    this.#parse = client_parser(undefined, 'GET');
    const socket = isSecure
      ? connectTls({ host, port, servername: /^[\d.]+$|:/.test(host) ? '' : host, ALPNProtocols: ['http/1.1'] })
      : connectTcp({ host, port });
    this.#socket = socket;
    this.#timer = setTimeout(() => this.#refuse(), CONNECT_TIMEOUT);
    socket.once(isSecure ? 'secureConnect' : 'connect', () => {
      clearTimeout(this.#timer);
      this.#timer = setTimeout(() => this.#refuse(), HEADERS_TIMEOUT);
      socket.setNoDelay(true);
      socket.write(this.#request(headers), 'latin1');
    });
    socket.on('data', (data) => this.#onData(data));
    socket.on('error', () => {
      if (this.state === CONNECTING) this.#refuse();
      else this.state = CLOSING;
    });
    socket.on('close', () => this.#onClose());
  }

  #fire(event) {
    this.#object.dispatchEvent(event);
  }

  /** The request that opens the connection. */
  #request(own) {
    const list = new HeaderList(own);
    const [key, accept] = handshake();
    this.#accept = accept;
    list.append('sec-websocket-key', key);
    list.append('sec-websocket-version', '13');
    for (const protocol of this.#protocols) list.append('sec-websocket-protocol', protocol);
    list.append('sec-websocket-extensions', 'permessage-deflate; client_max_window_bits');
    if (!list.has('accept')) list.append('accept', '*/*');
    if (!list.has('accept-language')) list.append('accept-language', '*');
    list.set('sec-fetch-mode', 'websocket');
    for (const [name, value] of [
      ['user-agent', 'node'], ['pragma', 'no-cache'], ['cache-control', 'no-cache'],
      ['accept-encoding', this.url.protocol === 'wss:' ? 'br, gzip, deflate' : 'gzip, deflate'],
    ]) {
      if (!list.has(name)) list.append(name, value);
    }
    list.delete('host');
    const { host, pathname, search } = this.url;
    const lines = list.toList().map(([name, value]) => `${name}: ${value}\r\n`);
    return `GET ${pathname}${search} HTTP/1.1\r\nhost: ${host}\r\nconnection: upgrade\r\nupgrade: websocket\r\n`
      + `${lines.join('')}\r\n`;
  }

  #refuse() {
    if (this.state === CONNECTING) this.#fail('Received network error or non-101 status code.');
  }

  /** Ends a connection that something is wrong with. */
  #fail(reason) {
    this.#isStopped = true;
    clearTimeout(this.#timer);
    this.#socket.destroy();
    const wasConnecting = this.state === CONNECTING;
    if (wasConnecting) this.state = CLOSED;
    this.#fire(new ErrorEvent('error', { error: new Error(reason), message: reason }));
    if (wasConnecting) this.#fire(new CloseEvent('close', { wasClean: false, code: 1006 }));
  }

  /** Tells the server why, too. */
  #failWith(code, reason) {
    this.close(code, reason);
    this.#fail(reason);
  }

  #onData(data) {
    if (this.#isStopped) return;
    if (this.#parse === undefined) {
      this.#read(data);
      return;
    }
    const events = this.#parse(data);
    // Other responses may come before the one that counts.
    for (let at = 0; at < events.length && !this.#isStopped; at += 7) {
      if (events[at] !== 0) this.#refuse();
      else if (events[at + 1] === 101 || events[at + 1] >= 200) {
        this.#onResponse(events[at + 1], events[at + 3], events[at + 8]);
        return;
      }
    }
  }

  #onResponse(status, headers, rest) {
    this.#parse = undefined;
    clearTimeout(this.#timer);
    if (status !== 101) {
      this.#refuse();
      return;
    }
    const list = new HeaderList();
    for (let index = 0; index < headers.length; index += 2) list.append(headers[index], headers[index + 1]);
    const protocol = list.get('sec-websocket-protocol');
    const extensions = list.get('sec-websocket-extensions');
    const chosen = readExtensions(extensions ?? '');
    const problem = [
      [this.#protocols.length > 0 && !protocol, 'Server did not respond with sent protocols.'],
      [list.get('upgrade')?.toLowerCase() !== 'websocket', 'Server did not set Upgrade header to "websocket".'],
      [list.get('connection')?.toLowerCase() !== 'upgrade', 'Server did not set Connection header to "upgrade".'],
      [list.get('sec-websocket-accept') !== this.#accept, 'Incorrect hash received in Sec-WebSocket-Accept header.'],
      [extensions !== null && !chosen.has('permessage-deflate'), 'Sec-WebSocket-Extensions header does not match.'],
      [protocol !== null && !this.#protocols.includes(protocol), 'Protocol was not set in the opening handshake.'],
    ].find(([isWrong]) => isWrong);
    if (problem !== undefined) {
      this.#fail(problem[1]);
      return;
    }
    if (extensions !== null) {
      const bits = chosen.get('server_max_window_bits');
      const isValid = !bits || (/^\d+$/.test(bits) && bits >= 8 && bits <= 15);
      this.#inflate = isValid ? inflater(MAX_SIZE) : () => 'Invalid server_max_window_bits';
    }
    this.protocol = protocol ?? '';
    this.extensions = extensions ?? '';
    this.state = OPEN;
    this.#fire(new Event('open'));
    if (rest?.length > 0) this.#read(rest);
  }

  #onClose() {
    clearTimeout(this.#timer);
    if (this.state === CONNECTING) {
      this.#refuse();
      return;
    }
    // It never was a connection for the program, or it has heard of the end.
    if (this.state === CLOSED || this.#parse !== undefined) return;
    this.#isStopped = true;
    this.state = CLOSED;
    const [code, reason] = this.#reason ?? [this.#hasReceivedClose ? 1005 : 1006, ''];
    this.#fire(new CloseEvent('close', { wasClean: this.#hasSentClose && this.#hasReceivedClose, code, reason }));
  }

  /** The next bytes, or `undefined` if there aren't as many yet. */
  #take(count) {
    if (this.#size < count) return undefined;
    this.#size -= count;
    const first = this.#chunks[0];
    if (count === 0) return Buffer.alloc(0);
    if (first.length > count) {
      this.#chunks[0] = first.subarray(count);
      return first.subarray(0, count);
    }
    if (first.length === count) return this.#chunks.shift();
    const taken = [];
    let missing = count;
    let index = 0;
    for (; missing >= this.#chunks[index]?.length; index++) {
      taken.push(this.#chunks[index]);
      missing -= this.#chunks[index].length;
    }
    this.#chunks.splice(0, index);
    if (missing > 0) {
      taken.push(this.#chunks[0].subarray(0, missing));
      this.#chunks[0] = this.#chunks[0].subarray(missing);
    }
    return Buffer.concat(taken, count);
  }

  #read(data) {
    this.#chunks.push(data);
    this.#size += data.length;
    this.#run();
  }

  #run() {
    while (!this.#isStopped) {
      if (this.#frame === undefined && !this.#readHeader()) return;
      const own = this.#frame;
      if (own.length === undefined && !this.#readLength(own)) return;
      const body = this.#take(own.length);
      if (body === undefined) return;
      this.#frame = undefined;
      if (!isControl(own.opcode)) this.#onFragment(own, body);
      else {
        this.#onControl(own.opcode, body);
        if (this.#socket.writableNeedDrain && !this.#isStopped) {
          // A server that asks for answers has to read them.
          this.#socket.pause();
          this.#socket.once('drain', () => {
            this.#socket.resume();
            this.#run();
          });
          return;
        }
      }
    }
  }

  /** Whether there was a header to read, and it's right. */
  #readHeader() {
    const start = this.#take(2);
    if (start === undefined) return false;
    const [first, second] = start;
    const [opcode, isLast, length] = [first & 15, (first & 128) !== 0, second & 127];
    const isStart = opcode === TEXT || opcode === BINARY;
    const isOpen = this.#fragments !== undefined;
    const problem = [
      [opcode > BINARY && (opcode < CLOSE || opcode > PONG), 'Invalid opcode received'],
      [(second & 128) !== 0, 'Frame cannot be masked'],
      [(first & 64) !== 0 && this.#inflate === undefined, 'Expected RSV1 to be clear.'],
      [(first & 48) !== 0, 'RSV1, RSV2, RSV3 must be clear'],
      [!isLast && isControl(opcode), 'Invalid frame type was fragmented.'],
      [isStart && isOpen, 'Expected continuation frame'],
      [length > 125 && isControl(opcode), 'Control frame either too large or fragmented'],
      [opcode === CONTINUATION && !isOpen, 'Unexpected continuation frame'],
    ].find(([isWrong]) => isWrong);
    if (problem !== undefined) {
      this.#fail(problem[1]);
      return false;
    }
    if (isStart) {
      this.#fragments = { opcode, isCompressed: (first & 64) !== 0, chunks: [] };
      this.#fragmentsSize = 0;
    }
    this.#frame = { opcode, isLast, length: undefined, size: length };
    if (length < 126) return this.#setLength(this.#frame, length);
    return true;
  }

  #readLength(own) {
    const bytes = this.#take(own.size === 126 ? 2 : 8);
    if (bytes === undefined) return false;
    if (own.size === 126) return this.#setLength(own, bytes.readUInt16BE(0));
    if (bytes.readUInt32BE(0) !== 0 || bytes.readUInt32BE(4) > 2 ** 31 - 1) {
      this.#fail('Received payload length > 2^31 bytes.');
      return false;
    }
    return this.#setLength(own, bytes.readUInt32BE(4));
  }

  #setLength(own, length) {
    own.length = length;
    if (isControl(own.opcode) || length + this.#fragmentsSize <= MAX_SIZE) return true;
    this.#failWith(1009, 'Payload size exceeds maximum allowed size');
    return false;
  }

  #onFragment({ isLast }, body) {
    const { opcode, isCompressed, chunks } = this.#fragments;
    let data = body;
    if (isCompressed) {
      data = this.#inflate(body, isLast);
      if (typeof data === 'string') {
        this.#failWith(1007, data);
        return;
      }
    }
    if (chunks.length === MAX_FRAGMENTS) {
      this.#failWith(1008, 'Too many message fragments');
      return;
    }
    this.#fragmentsSize += data?.length ?? Infinity;
    if (this.#fragmentsSize > MAX_SIZE) {
      this.#failWith(1009, 'Max decompressed message size exceeded');
      return;
    }
    chunks.push(data);
    if (!isLast) return;
    this.#fragments = undefined;
    this.#onMessage(opcode, chunks.length === 1 ? data : Buffer.concat(chunks, this.#fragmentsSize));
    this.#fragmentsSize = 0;
  }

  #onMessage(opcode, bytes) {
    if (this.state !== OPEN) return;
    let data;
    if (opcode === TEXT) {
      try {
        data = decoder.decode(bytes);
      } catch {
        this.#fail('Received invalid UTF-8 in text frame.');
        return;
      }
    } else if (this.binaryType === 'blob') data = new Blob([bytes]);
    else data = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
    this.#fire(new MessageEvent('message', { origin: this.url.origin, data }));
  }

  #onControl(opcode, body) {
    if (opcode === PING) this.#socket.write(frame(PONG, body));
    if (opcode !== CLOSE) return;
    if (body.length === 1) {
      this.#fail('Received close frame with a 1-byte body.');
      return;
    }
    const code = body.length === 0 ? undefined : body.readUInt16BE(0);
    if (code !== undefined && !isStatusCode(code)) {
      this.#failWith(1002, 'Invalid status code');
      return;
    }
    let reason;
    try {
      reason = decoder.decode(body.subarray(2));
    } catch {
      this.#failWith(1007, 'Invalid UTF-8');
      return;
    }
    this.#reason = [code ?? 1005, reason];
    if (!this.#hasSentClose) {
      this.#socket.write(frame(CLOSE, body.subarray(0, 2)), (error) => {
        if (!error) this.#hasSentClose = true;
      });
    }
    this.state = CLOSING;
    this.#hasReceivedClose = true;
    this.#isStopped = true;
  }

  close(code, reason) {
    if (this.state === CONNECTING) {
      this.#fail('Connection was closed before it was established.');
      this.state = CLOSING;
    } else if (this.state === OPEN) {
      const body = Buffer.alloc(code === undefined ? 0 : 2);
      if (code !== undefined) body.writeUInt16BE(code, 0);
      this.#socket.write(frame(CLOSE, code === undefined ? body : Buffer.concat([body, Buffer.from(reason ?? '')])));
      this.#hasSentClose = true;
      this.state = CLOSING;
    }
  }

  send(data) {
    if (this.state === CONNECTING) throw new DOMException('Sent before connected.', 'InvalidStateError');
    if (this.state !== OPEN) return;
    const isText = typeof data === 'string';
    const isBlob = data instanceof Blob;
    const size = isText ? Buffer.byteLength(data) : isBlob ? data.size : data.byteLength;
    this.bufferedAmount += size;
    const finish = () => {
      this.bufferedAmount -= size;
    };
    if (isBlob) {
      this.#queue.push([data.arrayBuffer().then((bytes) => frame(BINARY, bytes)), finish]);
      if (!this.#isSending) this.#sendQueue();
      return;
    }
    const own = frame(isText ? TEXT : BINARY, data);
    // Messages stay in order.
    if (this.#isSending) this.#queue.push([own, finish]);
    else this.#socket.write(own, finish);
  }

  async #sendQueue() {
    this.#isSending = true;
    while (this.#queue.length > 0) {
      const [own, finish] = this.#queue.shift();
      this.#socket.write(own instanceof Promise ? await own : own, finish);
    }
    this.#isSending = false;
  }
}

let connectionOf;

export class WebSocket extends EventTarget {
  #connection;

  static {
    connectionOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#connection in value)) throw illegalInvocation();
      return value.#connection;
    };
  }

  constructor(url, protocols = []) {
    super();
    requireArguments(arguments.length, 1, 'WebSocket constructor');
    const isInit = isObject(protocols) && !(Symbol.iterator in protocols);
    const own = isInit ? toInit(protocols) : { protocols: toProtocols(protocols) };
    const address = checkedUrl(toUSVString(url));
    checkProtocols(own.protocols);
    let headers;
    if (own.headers !== undefined) {
      headers = new HeaderList();
      fill(new HeadersState(headers, 'none'), own.headers);
    }
    this.#connection = new Connection(this, address, own.protocols, headers);
  }

  close(code = undefined, reason = undefined) {
    const connection = connectionOf(this);
    const ownCode = code === undefined ? undefined : toClampedShort(code);
    const ownReason = reason === undefined ? undefined : toUSVString(reason);
    if (ownCode !== undefined && ownCode !== 1000 && (ownCode < 3000 || ownCode > 4999)) {
      throw new DOMException('invalid code', 'InvalidAccessError');
    }
    const length = Buffer.byteLength(ownReason ?? '');
    if (length > 123) throw syntaxError(`Reason must be less than 123 bytes; received ${length}`);
    connection.close(ownCode, ownReason);
  }

  send(data) {
    const connection = connectionOf(this);
    requireArguments(arguments.length, 1, 'WebSocket.send');
    const isBinary = data instanceof Blob || data instanceof ArrayBuffer || ArrayBuffer.isView(data);
    connection.send(isBinary ? data : toUSVString(data));
  }

  get readyState() {
    return connectionOf(this).state;
  }

  get bufferedAmount() {
    return connectionOf(this).bufferedAmount;
  }

  get url() {
    return connectionOf(this).url.href;
  }

  get extensions() {
    return connectionOf(this).extensions;
  }

  get protocol() {
    return connectionOf(this).protocol;
  }

  get onopen() {
    return connectionOf(this).handlers.open ?? null;
  }

  set onopen(handler) {
    setHandler(this, 'open', handler);
  }

  get onerror() {
    return connectionOf(this).handlers.error ?? null;
  }

  set onerror(handler) {
    setHandler(this, 'error', handler);
  }

  get onclose() {
    return connectionOf(this).handlers.close ?? null;
  }

  set onclose(handler) {
    setHandler(this, 'close', handler);
  }

  get onmessage() {
    return connectionOf(this).handlers.message ?? null;
  }

  set onmessage(handler) {
    setHandler(this, 'message', handler);
  }

  get binaryType() {
    return connectionOf(this).binaryType;
  }

  set binaryType(type) {
    connectionOf(this).binaryType = type === 'arraybuffer' ? type : 'blob';
  }
}
defineInterface(WebSocket, [
  'close', 'send', 'readyState', 'bufferedAmount', 'url', 'extensions', 'protocol', 'onopen', 'onerror', 'onclose',
  'onmessage', 'binaryType',
]);
for (const [name, value] of Object.entries({ CONNECTING, OPEN, CLOSING, CLOSED })) {
  for (const owner of [WebSocket, WebSocket.prototype]) Object.defineProperty(owner, name, { value, enumerable: true });
}

function setHandler(target, type, handler) {
  const { handlers } = connectionOf(target);
  if (handlers[type]) target.removeEventListener(type, handlers[type]);
  handlers[type] = typeof handler === 'function' ? handler : null;
  if (handlers[type]) target.addEventListener(type, handler);
}

defineGlobals({ WebSocket });
provide('websocket', { CloseEvent, MessageEvent, WebSocket });
