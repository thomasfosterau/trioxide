// What is between the protocol (`native:http2`), a session's connection and the classes of
// `node:http2`: when to read, when to write, and whom to tell what happened.

import { _startReading, _stopReading, kConsume } from 'internal/net';
import { systemError } from 'internal/errors';
import { NghttpError, TOO_MANY_INVALID_FRAMES } from 'internal/http2/errors';
import {
  available,
  consume,
  create,
  drop_body,
  end_body,
  forget,
  go_away,
  has_events,
  next_event,
  output_length,
  push,
  receive,
  request,
  reset,
  resize_window,
  run,
  send,
  send_altsvc,
  send_end,
  send_headers,
  send_origins,
  send_ping,
  send_settings,
  set_next_id,
  settings_of,
  state,
  stream_state,
  take_output,
  terminate,
  wait_for_trailers,
  wants_read,
  wants_write,
  write,
} from 'native:http2';

const { setImmediate } = globalThis;

const CANCEL = 8;
const ENHANCE_YOUR_CALM = 11;

// Faults, as `Fault` in `trioxide_host::http2` has them
const PROTOCOL_ERROR = -505;
const STREAM_CLOSED = -510;
const STREAM_CLOSING = -511;
const FLOW_CONTROL = -524;
const SESSION_CLOSING = -530;
const CALLBACK_FAILED = -902;

/** How much may wait to be sent while something arrives. */
const MOST_WAITING = 4096;

// What follows headers
const NOTHING = 0;
const BODY = 1;
const MORE_HEADERS = 2;

const optional = (value, otherwise, least = 0) => (typeof value === 'number' ? Math.max(least, value) : otherwise);
/** Where `settings_of` has how many streams there may be. */
const MAX_CONCURRENT_STREAMS = 5;

const isUint32 = (value) => value === value >>> 0;

// Of what a session sends
const PREFACE_LENGTH = 24;
const HEAD_LENGTH = 9;
const DATA = 0;

export class SessionHandle {
  /** The streams that weren't destroyed yet, by their numbers. */
  streams = new Map();
  isDestroyed = false;
  /** Whether the session closes once its streams have ended. */
  isClosing = false;
  /** How often something was sent, and that number when the program last wrote. */
  sentCount = 0;
  sentCountAtWrite = 0;

  #id;
  #socket;
  #events;
  #mostPings;
  #mostSettings;
  #mostInvalid;
  #mostRejected;
  #invalidCount = 0;
  #rejectedCount = 0;
  #pings = [];
  #settings = [];

  /** What arrived and wasn't read yet, from this position in the first. */
  #input = [];
  #offset = 0;
  #isReading = false;
  #isPaused = false;

  /** From when output is gathered to when it is sent. */
  #isSending = false;
  #isWriting = false;
  #isScheduled = false;
  /** How deep in `receive` and `#send` this is. */
  #depth = 0;
  /** Whether nothing but the event loop called this. */
  #isAtLoop = false;
  #resets = [];
  #writes = new Map();
  #lastWrite = 0;

  /** `events` has the functions to call for what happens, with `owner` or a stream. */
  constructor(owner, isServer, socket, events, options) {
    this.owner = owner;
    this.#socket = socket;
    this.#events = events;
    this.#mostPings = optional(options.maxOutstandingPings, 10);
    this.#mostSettings = optional(options.maxOutstandingSettings, 10, 1);
    this.#mostInvalid = isUint32(options.maxSessionInvalidFrames) ? options.maxSessionInvalidFrames : 1000;
    this.#mostRejected = isUint32(options.maxSessionRejectedStreams) ? options.maxSessionRejectedStreams : 100;
    this.#id = create(
      isServer,
      optional(options.maxDeflateDynamicTableSize, 4096),
      optional(options.peerMaxConcurrentStreams, 100),
      optional(options.maxSendHeaderBlockLength, 65536),
      optional(options.maxSettings, 32, 1),
      optional(options.paddingStrategy, 0),
      optional(options.streamResetBurst, 1000, 1),
      optional(options.streamResetRate, 33, 1),
      optional(options.maxHeaderListPairs, 128, isServer ? 4 : 1),
      options.strictFieldWhitespaceValidation === false,
      optional(options.maxReservedRemoteStreams, 200),
    );
    if (kConsume in socket) {
      socket[kConsume] = (bytes) => this.#fromLoop(() => this.receive(bytes));
      _startReading(socket);
    } else {
      socket.on('data', (bytes) => this.receive(bytes));
      socket.on('end', () => socket.end(() => socket.destroy()));
    }
  }

  // Reading

  #startReading() {
    if (kConsume in this.#socket) _startReading(this.#socket);
    else this.#socket.resume();
  }

  #stopReading() {
    this.#isPaused = true;
    if (kConsume in this.#socket) _stopReading(this.#socket);
    else this.#socket.pause();
  }

  receive(bytes) {
    if (this.isDestroyed) return;
    this.#input.push(bytes);
    if (!this.#isReading) this.#read();
  }

  #read() {
    this.#isReading = true;
    this.#depth++;
    try {
      while (this.#input.length > 0 && !this.isDestroyed) {
        const amount = receive(this.#id, this.#input[0], this.#offset);
        this.#offset += Math.max(amount, 0);
        const [hasData, failure] = this.#dispatch();
        if (amount < 0 || failure !== undefined) {
          this.#input.length = 0;
          this.#offset = 0;
          if (!this.isDestroyed) {
            const error = new NghttpError(amount < 0 ? amount : CALLBACK_FAILED, failure || undefined);
            this.#tell(() => this.#events.error(this.owner, error));
          }
          return;
        }
        if (this.#input.length > 0 && this.#offset >= this.#input[0].length) {
          this.#input.shift();
          this.#offset = 0;
        }
        // The rest waits until this side can answer.
        if (hasData && this.#isWriting) return;
      }
      if (this.isDestroyed) this.#input.length = 0;
      else this.#send();
    } finally {
      this.#isReading = false;
      this.#depth--;
      this.#schedule();
    }
  }

  // Telling

  #fromLoop(action) {
    this.#isAtLoop = true;
    try {
      action();
    } finally {
      this.#isAtLoop = false;
    }
  }

  /** Calls something of the program. What the event loop calls has its ticks and jobs right after. */
  #tell(action) {
    if (!this.#isAtLoop) {
      action();
      return;
    }
    this.#isAtLoop = false;
    try {
      run(action);
    } finally {
      this.#isAtLoop = true;
    }
  }

  /** Tells what happened. Returns whether there was data, and a code if the session can't go on. */
  #dispatch() {
    let hasData = false;
    let failure;
    for (let event; (event = next_event(this.#id)) !== undefined; ) {
      const [kind, ...values] = event;
      if (this.isDestroyed && kind !== 'written') continue;
      hasData ||= kind === 'data';
      failure ??= this.#on[kind](...values);
    }
    return [hasData, failure];
  }

  /** What to do about each event of `next_event`. */
  #on = {
    headers: (id, category, flags, list, sensitive) => {
      let stream = this.streams.get(id);
      if (stream === undefined) {
        if (this.streams.size >= settings_of(this.#id, true)[MAX_CONCURRENT_STREAMS]) {
          if (this.#rejectedCount++ > this.#mostRejected) return '';
          reset(this.#id, id, ENHANCE_YOUR_CALM);
          return undefined;
        }
        this.#rejectedCount = 0;
        stream = this.#open(id);
      }
      this.#tell(() => this.#events.headers(this.owner, stream, category, flags, list, sensitive));
      return undefined;
    },
    data: (id, bytes) => {
      // The connection doesn't wait for the program, only the stream does.
      consume(this.#id, 0, bytes.length);
      const stream = this.streams.get(id);
      if (stream === undefined) return;
      const { length } = bytes;
      this.#tell(() => this.#events.data(stream, bytes));
      if (stream.isReading) consume(this.#id, id, length);
      else stream.unconsumed += length;
      const isMuch =
        output_length(this.#id) > MOST_WAITING || available(this.#id, id) > MOST_WAITING;
      if (isMuch) this.#send();
    },
    dataEnd: (id, isEmpty, ends) => {
      if (ends) {
        const stream = this.streams.get(id);
        if (stream !== undefined) this.#tell(() => this.#events.end(stream));
      } else if (isEmpty && this.#invalidCount++ > this.#mostInvalid) return TOO_MANY_INVALID_FRAMES;
      return undefined;
    },
    settings: (isAck) => {
      if (!isAck) {
        this.#tell(() => this.#events.settings(this.owner));
        return undefined;
      }
      const settings = this.#settings.shift();
      if (settings === undefined) return this.#failProtocol();
      this.#tell(() => settings.callback(true, performance.now() - settings.startTime));
      return undefined;
    },
    ping: (isAck, payload) => {
      if (!isAck) {
        this.#tell(() => this.#events.ping(this.owner, payload));
        return undefined;
      }
      const ping = this.#pings.shift();
      if (ping === undefined) return this.#failProtocol();
      this.#tell(() => ping.callback(true, performance.now() - ping.startTime, payload));
      return undefined;
    },
    goaway: (code, last, data) => {
      this.#tell(() => this.#events.goaway(this.owner, code, last, data));
    },
    altsvc: (id, origin, value) => {
      this.#tell(() => this.#events.altsvc(this.owner, id, origin, value));
    },
    origin: (origins) => {
      this.#tell(() => this.#events.origin(this.owner, origins));
    },
    invalid: (fault) => {
      if (this.#invalidCount++ > this.#mostInvalid) return TOO_MANY_INVALID_FRAMES;
      if ([PROTOCOL_ERROR, STREAM_CLOSED, FLOW_CONTROL].includes(fault)) this.#failWith(fault);
      return undefined;
    },
    close: (id, code) => {
      this.#close(id, code);
    },
    notSent: (id, type, fault) => {
      // These are for frames of streams that ended meanwhile.
      if ([SESSION_CLOSING, STREAM_CLOSED, STREAM_CLOSING].includes(fault)) return;
      this.#tell(() => this.#events.frameError(this.owner, id, type, fault));
    },
    trailers: (id) => {
      const stream = this.streams.get(id);
      if (stream !== undefined) this.#tell(() => this.#events.trailers(stream));
    },
    written: (write) => {
      this.#finish(write);
    },
  };

  #failWith(fault) {
    this.#tell(() => this.#events.error(this.owner, new NghttpError(fault)));
  }

  /** The other side acknowledged what nobody sent. */
  #failProtocol() {
    this.#failWith(PROTOCOL_ERROR);
  }

  #close(id, code) {
    const stream = this.streams.get(id);
    if (stream === undefined) return;
    if (code === 0 && wants_write(this.#id)) {
      // Its trailers may not be sent yet.
      setImmediate(() => {
        if (!this.isDestroyed) this.#close(id, code);
      });
      return;
    }
    this.#tell(() => {
      if (!this.#events.close(stream, code)) stream.destroy();
    });
  }

  // Writing

  /** Sends what there is, unless something is being sent. Returns whether it could. */
  #send() {
    if (this.#isSending) return false;
    this.#isSending = true;
    this.#isScheduled = false;
    this.#depth++;
    try {
      this.#dispatch();
      while (send(this.#id)) this.#dispatch();
      this.#dispatch();
      const output = take_output(this.#id);
      if (output === undefined || this.#socket.destroyed) this.#sent(output?.[1] ?? []);
      else this.#write(...output);
    } finally {
      this.#depth--;
      this.#schedule();
    }
    return true;
  }

  #write(bytes, writes) {
    this.sentCount++;
    this.#isWriting = true;
    let isNow = true;
    const done = (error) => {
      this.#isWriting = false;
      if (isNow) this.#sent(writes, error);
      else if (kConsume in this.#socket) this.#fromLoop(() => this.#afterWrite(writes, error));
      else this.#afterWrite(writes, error);
    };
    if (kConsume in this.#socket) this.#socket._write(bytes, undefined, done);
    else {
      const pieces = piecesOf(bytes);
      const last = pieces.pop();
      this.#socket.cork();
      for (const piece of pieces) this.#socket.write(piece);
      this.#socket.write(last, done);
      this.#socket.uncork();
    }
    isNow = false;
    if (this.#isWriting && !this.isDestroyed) this.#stopReading();
  }

  #sent(writes, error) {
    this.#isSending = false;
    for (const write of writes) this.#finish(write, error);
    if (this.#resets.length > 0) {
      const resets = this.#resets;
      this.#resets = [];
      this.#send();
      for (const stream of resets) stream.flushReset();
    }
    if (this.isClosing && !this.isDestroyed && !this.hasPending() && !wants_read(this.#id)) {
      this.#tell(() => this.#events.idle(this.owner));
    }
  }

  #afterWrite(writes, error) {
    this.#sent(writes, error);
    if (this.isDestroyed) {
      this.#tell(() => this.#finishDestroy());
      return;
    }
    if (this.#isPaused && !this.#isWriting && wants_read(this.#id)) {
      this.#isPaused = false;
      this.#startReading();
    }
    if (this.#input.length > 0 && !this.#isReading) this.#read();
    this.#schedule();
  }

  /** Sends soon, after the program did what it does now. */
  #schedule() {
    if (this.#isScheduled || this.#depth > 0 || this.isDestroyed) return;
    if (!wants_write(this.#id) && !has_events(this.#id)) return;
    this.#isScheduled = true;
    setImmediate(() => {
      const isDue = this.#isScheduled && !this.isDestroyed;
      this.#isScheduled = false;
      if (isDue) this.#send();
    });
  }

  #finish(write, error) {
    const callback = this.#writes.get(write);
    this.#writes.delete(write);
    if (callback !== undefined) this.#tell(() => callback(error));
  }

  // What the classes ask for

  hasPending() {
    return this.#isWriting || wants_write(this.#id);
  }

  #open(id) {
    const stream = new StreamHandle(this, id);
    this.streams.set(id, stream);
    return stream;
  }

  /** Opens a stream for a request. Returns what is wrong if it can't. */
  request(headers, isEmpty, hasTrailers) {
    const id = request(this.#id, headers, isEmpty ? NOTHING : BODY);
    if (id < 0) return id;
    if (hasTrailers) wait_for_trailers(this.#id, id);
    this.#schedule();
    return this.#open(id);
  }

  settings(pairs, callback) {
    if (this.#settings.length >= this.#mostSettings) return false;
    this.#settings.push({ callback, startTime: performance.now() });
    send_settings(this.#id, pairs);
    this.#schedule();
    return true;
  }

  ping(payload, callback) {
    if (this.#pings.length >= this.#mostPings) {
      callback(false);
      return false;
    }
    const startTime = performance.now();
    let own = payload;
    if (own === undefined) {
      own = Buffer.alloc(8);
      own.writeDoubleLE(startTime);
    }
    this.#pings.push({ callback, startTime });
    send_ping(this.#id, own);
    this.#schedule();
    return true;
  }

  goaway(code, last, data) {
    go_away(this.#id, code, last, data ?? '');
    this.#schedule();
  }

  altsvc(id, origin, value) {
    send_altsvc(this.#id, id, origin, value);
    this.#schedule();
  }

  origin(origins) {
    send_origins(this.#id, origins);
    this.#schedule();
  }

  setNextId(id) {
    return set_next_id(this.#id, id);
  }

  resizeWindow(size) {
    resize_window(this.#id, size);
    this.#schedule();
  }

  settingsOf(isLocal) {
    return settings_of(this.#id, isLocal);
  }

  state() {
    return state(this.#id);
  }

  /** Ends the session, telling the other side why unless the connection is closed. Calls `done` once
   * nothing is being sent. */
  destroy(code, isSocketClosed, done) {
    this.#stopReading();
    if (!isSocketClosed) {
      terminate(this.#id, code);
      this.#send();
    }
    this.isDestroyed = true;
    this.#done = done;
    if (!this.#isWriting) setImmediate(() => this.#finishDestroy());
    setImmediate(() => {
      const pings = this.#pings;
      this.#pings = [];
      for (const { callback } of pings) callback(false);
    });
  }

  #done;

  #finishDestroy() {
    const done = this.#done;
    this.#done = undefined;
    if (kConsume in this.#socket) this.#socket[kConsume] = null;
    // Streams tell their writes that they won't be done before that.
    setImmediate(() => forget(this.#id));
    done?.();
  }

  // What streams ask for

  /** Lets a stream use `native:http2` and then sends what comes of it. */
  _use(action) {
    const result = action(this.#id);
    this.#schedule();
    return result;
  }

  _write(id, chunks, callback) {
    this.#lastWrite = (this.#lastWrite + 1) >>> 0;
    this.#writes.set(this.#lastWrite, callback);
    const length = write(this.#id, id, chunks, this.#lastWrite);
    this.#schedule();
    return length;
  }

  _reset(stream, code) {
    const isWithin = this.#depth > 0;
    const hasMore = !isWithin || available(this.#id, stream.id) > 0;
    // What waits is sent before it, for the protocol would forget it.
    if ((isWithin && code === CANCEL) || (hasMore && !this.#send())) this.#resets.push(stream);
    else stream.flushReset();
  }

  _forget(stream) {
    if (this.#resets.includes(stream)) stream.flushReset();
    this.streams.delete(stream.id);
    setImmediate(() => {
      const error = systemError(['ECANCELED', -125], 'write');
      for (const write of drop_body(this.#id, stream.id)) this.#finish(write, error);
    });
  }
}

/** What to write to streams that aren't connections: one after another, so that what the other side
 * does about each frame comes before the next. */
function piecesOf(bytes) {
  const pieces = [];
  let start = 0;
  const take = (length) => {
    if (length === 0) return;
    pieces.push(bytes.subarray(start, start + length));
    start += length;
  };
  // No frame is so long that it starts with the `P` of what clients start with.
  if (bytes[0] === 0x50) take(PREFACE_LENGTH);
  while (start < bytes.length) {
    const length = bytes.readUIntBE(start, 3);
    if (bytes[start + 3] === DATA) {
      take(HEAD_LENGTH);
      take(length);
    } else take(HEAD_LENGTH + length);
  }
  return pieces;
}

/** One stream of a session. */
export class StreamHandle {
  owner = undefined;
  isDestroyed = false;
  isReading = false;
  /** How much arrived that the other side wasn't told may be followed by more. */
  unconsumed = 0;
  #session;
  #isShut = false;
  #code = 0;

  constructor(session, id) {
    this.#session = session;
    this.id = id;
  }

  readStart() {
    if (this.isDestroyed) return;
    this.isReading = true;
    const { unconsumed } = this;
    if (unconsumed === 0) return;
    this.unconsumed = 0;
    this.#session._use((session) => consume(session, this.id, unconsumed));
  }

  readStop() {
    this.isReading = false;
  }

  respond(headers, isEmpty, hasTrailers) {
    this.#session._use((session) => {
      if (hasTrailers) wait_for_trailers(session, this.id);
      send_headers(session, this.id, headers, isEmpty || this.#isShut ? NOTHING : BODY);
    });
  }

  info(headers) {
    this.#session._use((session) => send_headers(session, this.id, headers, MORE_HEADERS));
  }

  /** Returns what is wrong, or 0. */
  trailers(headers) {
    return this.#session._use((session) => {
      // Some browsers can't read empty trailers.
      if (headers === '') return send_end(session, this.id);
      send_headers(session, this.id, headers, NOTHING);
      return 0;
    });
  }

  /** Promises a stream. Returns what is wrong if that can't be. */
  push(headers) {
    const session = this.#session;
    const id = session._use((number) => push(number, this.id, headers));
    if (id < 0) return id;
    const stream = new StreamHandle(session, id);
    session.streams.set(id, stream);
    return stream;
  }

  /** Writes chunks, each with its encoding after it. Returns their length. */
  write(chunks, callback) {
    if (this.isDestroyed || this.#isShut) {
      callback(systemError(['EOF', -4095], 'write'));
      return 0;
    }
    return this.#session._write(this.id, chunks, callback);
  }

  shutdown() {
    if (this.isDestroyed) return;
    this.#isShut = true;
    this.#session._use((session) => end_body(session, this.id));
  }

  reset(code) {
    if (this.isDestroyed) return;
    this.#code = code;
    this.#session._reset(this, code);
  }

  flushReset() {
    if (this.isDestroyed) return;
    this.#session._use((session) => reset(session, this.id, this.#code));
  }

  state() {
    return this.#session._use((session) => stream_state(session, this.id));
  }

  destroy() {
    if (this.isDestroyed) return;
    this.#session._forget(this);
    this.isDestroyed = true;
  }
}
