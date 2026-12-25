// `Http2Stream`: one request and its response, as a stream.

import { Duplex } from 'stream';
import {
  AbortError,
  checkBoolean,
  checkFunction,
  checkInteger,
  invalidArgumentType,
  outOfRange,
} from 'internal/errors';
import { REASONS } from 'internal/http2/constants';
import {
  NghttpError,
  checkOptionalObject,
  invalidStream,
  streamError,
  trailersNotReady,
  trailersSent,
} from 'internal/http2/errors';
import { checkTrailerPseudo, kSensitiveHeaders, writeHeaders } from 'internal/http2/headers';
import { deprecate } from 'internal/util/deprecate';
import { inspect } from 'native:util';

const { clearTimeout, setImmediate, setTimeout } = globalThis;

export const kHandle = Symbol('kHandle');
export const kId = Symbol('kId');
export const kInfoHeaders = Symbol('kInfoHeaders');
export const kInit = Symbol('kInit');
export const kIsServer = Symbol('kIsServer');
export const kMaybeDestroy = Symbol('kMaybeDestroy');
export const kProceed = Symbol('kProceed');
export const kProxySocket = Symbol('kProxySocket');
export const kRawHeaders = Symbol('kRawHeaders');
export const kRequest = Symbol('kRequest');
export const kSentHeaders = Symbol('kSentHeaders');
export const kSession = Symbol('kSession');
export const kState = Symbol('kState');
export const kUpdateTimer = Symbol('kUpdateTimer');
const kSentTrailers = Symbol('kSentTrailers');
const kTimeout = Symbol('kTimeout');
const kWrite = Symbol('kWrite');

export const NO_ERROR = 0;
export const INTERNAL_ERROR = 2;
export const REFUSED_STREAM = 7;
export const CANCEL = 8;
const UINT32 = 2 ** 32 - 1;
const LONGEST_DELAY = 2 ** 31 - 1;

/** Calls what `util.inspect` shows of a session or a stream. */
export const shown = (depth, name, describe) => (depth < 0 ? undefined : `${name} ${inspect(describe(), {})}`);

/** `setTimeout` of streams and sessions: an event after some time in which nothing happened. */
export function setInactivityTimeout(delay, callback) {
  if (this.destroyed) return this;
  this.timeout = delay;
  if (typeof delay !== 'number') throw invalidArgumentType('msecs', 'of type number', delay);
  if (!(delay >= 0 && Number.isFinite(delay))) throw outOfRange('msecs', 'a non-negative finite number', delay);
  clearTimeout(this[kTimeout]);
  if (callback !== undefined) checkFunction(callback, 'callback');
  if (delay === 0) {
    if (callback !== undefined) this.removeListener('timeout', callback);
    return this;
  }
  this[kTimeout] = setTimeout(() => onInactive(this), Math.min(delay, LONGEST_DELAY)).unref();
  this[kSession]?.[kUpdateTimer]();
  if (callback !== undefined) this.once('timeout', callback);
  return this;
}

export const refreshTimer = (self) => self[kTimeout]?.refresh();

function onInactive(self) {
  if (self.destroyed) return;
  const handle = self instanceof Http2Stream ? self[kSession]?.[kHandle] : self[kHandle];
  // Something large may take long to send.
  if (self[kState].writeQueueSize > 0 && handle !== undefined && handle.sentCountAtWrite !== handle.sentCount) {
    handle.sentCountAtWrite = handle.sentCount;
    self[kUpdateTimer]();
    return;
  }
  self.emit('timeout');
}

// How a stream is closed

const LET_CLOSE = 0;
const RESET = 1;
const RESET_NOW = 2;

export function closeStream(stream, code, how = RESET) {
  const state = stream[kState];
  state.isClosed = true;
  state.rstCode = code;
  stream.setTimeout(0);
  stream.removeAllListeners('timeout');
  const isEnding = stream._writableState.ending;
  if (!isEnding) {
    if (!state.isAborted) {
      state.isAborted = true;
      stream.emit('aborted');
    }
    stream.end();
  }
  if (how === LET_CLOSE) return;
  if (!isEnding || stream.writableFinished || code !== NO_ERROR || how === RESET_NOW) finishClose(stream, code);
  else {
    state.isResetLater = true;
    stream.once('finish', () => finishClose(stream, code));
  }
}

function finishClose(stream, code) {
  stream[kState].isResetLater = false;
  const reset = () => stream[kHandle]?.reset(code);
  if (stream.pending) {
    stream.push(null);
    stream.once('ready', reset);
  } else reset();
}

/** The protocol closed a stream. Returns whether anything knew of the stream. */
export function onStreamClose(handle, code) {
  const stream = handle.owner;
  if (!stream || stream.destroyed) return false;
  if (!stream.closed) closeStream(stream, code, LET_CLOSE);
  const state = stream[kState];
  state.isResetLater = false;
  if (!stream.readable || code !== NO_ERROR) {
    stream.destroy();
    return true;
  }
  // The program may still read what arrived.
  stream.on('end', stream[kMaybeDestroy]);
  stream.push(null);
  // Without anyone who reads, nobody would find the end.
  if (stream[kSession][kIsServer] && !state.didRead && stream.readableFlowing === null) stream.resume();
  else stream.read(0);
  return true;
}

export function onStreamData(handle, bytes) {
  const stream = handle.owner;
  if (stream === undefined) return;
  stream[kUpdateTimer]();
  if (!stream.destroyed && !stream.push(bytes)) handle.readStop();
}

export function onStreamEnd(handle) {
  const stream = handle.owner;
  if (stream === undefined) return;
  stream[kUpdateTimer]();
  if (stream._readableState.endEmitted) {
    stream[kMaybeDestroy]();
    return;
  }
  stream.on('end', stream[kMaybeDestroy]);
  stream.push(null);
  stream.read(0);
}

export function onStreamTrailers(handle) {
  const stream = handle.owner;
  if (stream === undefined) return;
  stream[kState].areTrailersReady = true;
  if (stream.destroyed || stream.closed) return;
  if (!stream.emit('wantTrailers')) stream.sendTrailers({});
}

// How a stream writes

function shutdownWritable(stream, callback) {
  const handle = stream[kHandle];
  const state = stream[kState];
  if (!handle || state.isShutdown) {
    callback();
    return;
  }
  state.isShutdown = true;
  handle.shutdown();
  stream.on('finish', () => stream[kMaybeDestroy]());
  callback();
}

function finishTrailers(stream, headers) {
  if (stream.destroyed || stream[kHandle] === undefined) return;
  stream[kState].hasTrailers = false;
  const fault = stream[kHandle].trailers(headers);
  if (fault < 0) stream.destroy(new NghttpError(fault));
  else stream[kMaybeDestroy]();
}

export function trackWrite(stream, amount) {
  const session = stream[kSession];
  stream[kState].writeQueueSize += amount;
  session[kState].writeQueueSize += amount;
  session[kHandle].sentCountAtWrite = session[kHandle].sentCount;
}

function onResume(stream) {
  if (!stream.destroyed) stream[kHandle]?.readStart();
}

export class Http2Stream extends Duplex {
  constructor(session, options) {
    super({ ...options, allowHalfOpen: true, decodeStrings: false, autoDestroy: false });
    // What is written waits until the stream has a number.
    this.cork();
    this[kSession] = session;
    session[kState].pendingStreams.add(this);
    // Nothing is read before the program asks.
    this._readableState.readingMore = true;
    this[kTimeout] = null;
    this[kState] = {
      didRead: false,
      isClosed: false,
      areHeadersSent: false,
      isHeadRequest: false,
      isAborted: false,
      hasTrailers: false,
      areTrailersReady: false,
      isResetLater: false,
      isShutdown: false,
      endAfterHeaders: false,
      rstCode: NO_ERROR,
      writeQueueSize: 0,
    };
    this[kRequest] = null;
    this[kProxySocket] = null;
    this.on('pause', () => {
      if (!this.destroyed && !this.pending) this[kHandle]?.readStop();
    });
  }

  [kUpdateTimer]() {
    if (this.destroyed) return;
    refreshTimer(this);
    this[kSession]?.[kUpdateTimer]();
  }

  /** The stream has a number and something to use. */
  [kInit](handle) {
    const state = this[kSession][kState];
    state.pendingStreams.delete(this);
    state.streams.set(handle.id, this);
    this[kId] = handle.id;
    handle.owner = this;
    this[kHandle] = handle;
    this.uncork();
    this.emit('ready');
  }

  [Symbol.for('nodejs.util.inspect.custom')](depth) {
    const describe = () => ({
      id: this[kId] || '<pending>',
      closed: this.closed,
      destroyed: this.destroyed,
      state: this.state,
      readableState: this._readableState,
      writableState: this._writableState,
    });
    return shown(depth, 'Http2Stream', describe) ?? this;
  }

  get bufferSize() {
    return this[kState].writeQueueSize + this.writableLength;
  }

  get endAfterHeaders() {
    return this[kState].endAfterHeaders;
  }

  get sentHeaders() {
    const raw = this[kRawHeaders];
    if (this[kSentHeaders] || !raw) return this[kSentHeaders];
    const headers = { __proto__: null };
    for (let i = 0; i < raw.length; i += 2) {
      const existing = headers[raw[i]];
      if (existing === undefined) headers[raw[i]] = raw[i + 1];
      else if (Array.isArray(existing)) existing.push(raw[i + 1]);
      else headers[raw[i]] = [existing, raw[i + 1]];
    }
    if (raw[kSensitiveHeaders] !== undefined) headers[kSensitiveHeaders] = raw[kSensitiveHeaders];
    this[kSentHeaders] = headers;
    return headers;
  }

  get sentTrailers() {
    return this[kSentTrailers];
  }

  get sentInfoHeaders() {
    return this[kInfoHeaders];
  }

  get pending() {
    return this[kId] === undefined;
  }

  get id() {
    return this[kId];
  }

  get session() {
    return this[kSession];
  }

  get headersSent() {
    return this[kState].areHeadersSent;
  }

  get aborted() {
    return this[kState].isAborted;
  }

  get headRequest() {
    return this[kState].isHeadRequest;
  }

  get rstCode() {
    return this[kState].rstCode;
  }

  get closed() {
    return this[kState].isClosed;
  }

  get state() {
    if (this.destroyed || this.pending || this[kHandle] === undefined) return {};
    const [state, localClose, remoteClose, localWindowSize] = this[kHandle].state() ?? [1, 0, 0, 0];
    return {
      state,
      weight: 16,
      sumDependencyWeight: 0,
      localClose: Number(localClose),
      remoteClose: Number(remoteClose),
      localWindowSize,
    };
  }

  [kWrite](chunks, callback) {
    if (this.pending) {
      this.once('ready', () => this[kWrite](chunks, callback));
      return;
    }
    if (this.destroyed) return;
    if (this[kHandle] === undefined) {
      callback(invalidStream());
      return;
    }
    this[kUpdateTimer]();
    if (!this.headersSent) this[kProceed]();

    // The stream ends with its last write if the program ends it at once.
    const errors = [];
    let left = 2;
    const done = (error) => {
      if (error) errors.push(error);
      if (--left > 0) return;
      if (errors.length > 0) this.destroy(errors[0]);
      callback(errors[0]);
    };
    process.nextTick(() => {
      const { buffered, ending } = this._writableState;
      if (errors.length > 0 || !ending || buffered.length > 0 || this[kState].hasTrailers) done();
      else shutdownWritable(this, done);
    });
    let bytes = 0;
    bytes = this[kHandle].write(chunks, (error) => {
      if (!error && !this.destroyed) {
        this[kUpdateTimer]();
        this[kState].writeQueueSize -= bytes;
        this[kSession][kState].writeQueueSize -= bytes;
      }
      done(error);
    });
    if (this[kHandle] !== undefined) trackWrite(this, bytes);
  }

  _write(data, encoding, callback) {
    this[kWrite]([data, encoding], callback);
  }

  _writev(chunks, callback) {
    this[kWrite](chunks.flatMap(({ chunk, encoding }) => [chunk, encoding]), callback);
  }

  _final(callback) {
    if (this.pending) this.once('ready', () => this._final(callback));
    else shutdownWritable(this, callback);
  }

  _read() {
    if (this.destroyed) {
      this.push(null);
      return;
    }
    const state = this[kState];
    if (!state.didRead) {
      this._readableState.readingMore = false;
      state.didRead = true;
    }
    if (this.pending) this.once('ready', () => onResume(this));
    else onResume(this);
  }

  sendTrailers(headers) {
    if (this.destroyed || this.closed) throw invalidStream();
    if (this[kSentTrailers]) throw trailersSent();
    if (!this[kState].areTrailersReady) throw trailersNotReady();
    checkOptionalObject(headers, 'headers');
    const own = Object.assign({ __proto__: null }, headers);
    this[kUpdateTimer]();
    const text = writeHeaders(own, checkTrailerPseudo);
    this[kSentTrailers] = own;
    // The end of the body may be about to be sent.
    setImmediate(finishTrailers, this, text);
  }

  close(code = NO_ERROR, callback = undefined) {
    checkInteger(code, 'code', 0, UINT32);
    if (callback !== undefined) checkFunction(callback, 'callback');
    if (this.closed) return;
    if (callback !== undefined) this.once('close', callback);
    closeStream(this, code);
  }

  _destroy(given, callback) {
    let error = given;
    const session = this[kSession];
    const handle = this[kHandle];
    const state = this[kState];
    const sessionState = session[kState];
    const sessionCode = sessionState.goawayCode || sessionState.destroyCode;
    let code = this.closed ? this.rstCode : sessionCode;
    if (error != null) code = sessionCode || (error instanceof AbortError ? CANCEL : INTERNAL_ERROR);

    if (!this.closed) closeStream(this, code, handle === undefined ? LET_CLOSE : RESET_NOW);
    else if (state.isResetLater) {
      state.isResetLater = false;
      handle?.reset(code);
    }
    this.push(null);
    if (handle === undefined) sessionState.pendingStreams.delete(this);
    else {
      handle.destroy();
      sessionState.streams.delete(this[kId]);
    }
    sessionState.writeQueueSize -= state.writeQueueSize;
    state.writeQueueSize = 0;

    if (error == null && code !== NO_ERROR && code !== CANCEL) error = streamError(REASONS[code] || code);
    this[kSession] = undefined;
    this[kHandle] = undefined;
    // This may have been what a session that closes waited for.
    setImmediate(() => session[kMaybeDestroy]());
    callback(error);
  }

  /** Destroys a stream that has nothing left to do. */
  [kMaybeDestroy](code = NO_ERROR) {
    if (code !== NO_ERROR) {
      this.destroy();
      return;
    }
    if (!this.writableFinished) return;
    if (!this.readable && this.closed) {
      this.destroy();
      return;
    }
    // A server that answered needn't wait for a body that nobody reads.
    const { didRead, hasTrailers } = this[kState];
    const isAnswered = this.headersSent && this[kSession]?.[kIsServer] && !hasTrailers;
    if (isAnswered && !didRead && this.readableFlowing === null) setImmediate(() => this.close());
  }
}

Object.defineProperty(Http2Stream.prototype, 'setTimeout', {
  configurable: true,
  enumerable: true,
  writable: true,
  value: setInactivityTimeout,
});

Http2Stream.prototype.priority = deprecate(
  function priority() {
    if (this.destroyed) throw invalidStream();
  },
  'http2Stream.priority is longer supported after priority signalling was deprecated in RFC 9113',
  'DEP0194',
);

/** Checks the options for the order of streams, which has no effect any more. */
export function checkPriority(options) {
  const { parent = 0, exclusive = false, silent = false } = options;
  if (typeof parent !== 'number') throw invalidArgumentType('options.parent', 'of type number', parent);
  if (!(parent >= 0)) throw outOfRange('options.parent', '>= 0', parent);
  checkBoolean(exclusive, 'options.exclusive');
  checkBoolean(silent, 'options.silent');
}
