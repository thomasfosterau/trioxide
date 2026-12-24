// Request (Fetch Standard §5.4).

import { cloneBody, defineBody, extractBody, isUnusable, toBodyInit } from 'internal/fetch/body';
import { HeaderList, createHeaders, fill, headersOf, toHeadersInit } from 'internal/fetch/headers';
import { parseUrl } from 'internal/fetch/response';
import {
  failure, illegalInvocation, requireArguments, toByteString, toDOMString, toDictionary,
  toUSVString,
} from 'internal/fetch/webidl';
import { INTERNAL, custom, defineClone, defineInterface } from 'internal/streams/common';
import { is_token as isToken } from 'native:http';
import { readableOf } from 'internal/streams/readable';
import { TransformStream } from 'internal/streams/transform';

const NORMALIZED = ['DELETE', 'GET', 'HEAD', 'OPTIONS', 'POST', 'PUT'];
const FORBIDDEN = ['CONNECT', 'TRACE', 'TRACK'];
const SIMPLE = ['GET', 'HEAD', 'POST'];

const orNull = (convert) => (value, prefix, argument) => (value === null ? null : convert(value, prefix, argument));
const unchanged = (value) => value;

const toRequestInit = toDictionary([
  ['method', [toByteString]],
  ['headers', [toHeadersInit]],
  ['body', [orNull(toBodyInit)]],
  ['referrer', [toUSVString]],
  ['referrerPolicy', [toDOMString, [
    '', 'no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin', 'strict-origin',
    'origin-when-cross-origin', 'strict-origin-when-cross-origin', 'unsafe-url',
  ]]],
  ['mode', [toDOMString, ['navigate', 'same-origin', 'no-cors', 'cors']]],
  ['credentials', [toDOMString, ['omit', 'same-origin', 'include']]],
  ['cache', [toDOMString, ['default', 'no-store', 'reload', 'no-cache', 'force-cache', 'only-if-cached']]],
  ['redirect', [toDOMString, ['follow', 'manual', 'error']]],
  ['integrity', [toDOMString]],
  ['keepalive', [Boolean]],
  ['signal', [unchanged]],
  ['window', [unchanged]],
  ['duplex', [toDOMString, ['half']]],
]);

let stateOf;

export class Request {
  /** The request of the standard, with its `signal`. */
  #state;
  #headers;

  static {
    stateOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#state in value)) throw illegalInvocation();
      return value.#state;
    };
  }

  constructor(input, init = {}) {
    if (input === INTERNAL) {
      const { state, guard } = init;
      this.#state = state;
      this.#headers = createHeaders(state.headers, guard);
      return;
    }
    requireArguments(arguments.length, 1, 'Request constructor');
    const other = input !== null && typeof input === 'object' && #state in input ? input.#state : undefined;
    const text = other === undefined ? toUSVString(input) : undefined;
    const options = toRequestInit(init, 'Request constructor', 'init');
    const hasOptions = Object.keys(options).length > 0;
    const state = other === undefined ? createState(checkedUrl(text)) : copyState(other);
    if (options.window != null) throw new TypeError("'window' option 'client' must be null");
    if (hasOptions) {
      state.referrer = 'about:client';
      state.referrerPolicy = '';
    }
    applyOptions(state, options);
    const signal = options.signal === undefined ? other?.signal : options.signal;
    this.#state = state;
    const controller = new AbortController();
    state.signal = controller.signal;
    if (signal != null) follow(controller, signal);

    const isRestricted = (options.mode ?? (other === undefined ? 'cors' : undefined)) === 'no-cors';
    if (isRestricted && !SIMPLE.includes(state.method)) {
      throw new TypeError(`'${state.method} is unsupported in no-cors mode.`);
    }
    this.#headers = createHeaders(state.headers, isRestricted ? 'request-no-cors' : 'request');
    if (options.headers !== undefined) {
      state.headers.clear();
      fill(headersOf(this.#headers), options.headers);
    }
    state.body = this.#extract(options, other);
  }

  #extract({ body, duplex }, other) {
    const state = this.#state;
    const inherited = other?.body ?? null;
    if ((body != null || inherited !== null) && (state.method === 'GET' || state.method === 'HEAD')) {
      throw new TypeError('Request with GET/HEAD method cannot have body.');
    }
    let own = null;
    if (body != null) {
      const extracted = extractBody(body, state.keepalive);
      own = extracted.body;
      if (extracted.type && !state.headers.has('content-type')) this.#headers.append('content-type', extracted.type);
    }
    const either = own ?? inherited;
    if (either !== null && either.source === null) {
      if (own !== null && duplex === undefined) {
        throw new TypeError('RequestInit: duplex option is required when sending a body.');
      }
      if (state.mode !== 'same-origin' && state.mode !== 'cors') {
        throw new TypeError('If request is made from ReadableStream, mode should be "same-origin" or "cors"');
      }
    }
    if (own !== null || inherited === null) return own;
    if (isUnusable(inherited)) {
      throw new TypeError('Cannot construct a Request with a Request object that has already been used.');
    }
    const identity = new TransformStream();
    inherited.stream.pipeThrough(identity);
    return { source: inherited.source, length: inherited.length, stream: identity.readable };
  }

  get method() {
    return stateOf(this).method;
  }

  get url() {
    return stateOf(this).url.href;
  }

  get headers() {
    stateOf(this);
    return this.#headers;
  }

  get destination() {
    stateOf(this);
    return '';
  }

  get referrer() {
    return stateOf(this).referrer;
  }

  get referrerPolicy() {
    return stateOf(this).referrerPolicy;
  }

  get mode() {
    return stateOf(this).mode;
  }

  get credentials() {
    return stateOf(this).credentials;
  }

  get cache() {
    return stateOf(this).cache;
  }

  get redirect() {
    return stateOf(this).redirect;
  }

  get integrity() {
    return stateOf(this).integrity;
  }

  get keepalive() {
    return stateOf(this).keepalive;
  }

  get isReloadNavigation() {
    stateOf(this);
    return false;
  }

  get isHistoryNavigation() {
    stateOf(this);
    return false;
  }

  get signal() {
    return stateOf(this).signal;
  }

  get body() {
    return stateOf(this).body?.stream ?? null;
  }

  get bodyUsed() {
    const { body } = stateOf(this);
    return body !== null && readableOf(body.stream).isDisturbed;
  }

  get duplex() {
    stateOf(this);
    return 'half';
  }

  clone() {
    const state = stateOf(this);
    if (isUnusable(state.body)) throw new TypeError('unusable');
    const copy = copyState(state);
    if (state.body !== null) copy.body = cloneBody(state.body);
    const controller = new AbortController();
    follow(controller, state.signal);
    copy.signal = controller.signal;
    return new Request(INTERNAL, { state: copy, guard: headersOf(this.#headers).guard });
  }

  [custom](depth, options, inspect) {
    const properties = {};
    for (const name of SHOWN) properties[name] = this[name];
    return `Request ${inspect(properties, { ...options, depth: options.depth ?? 2 })}`;
  }
}

const SHOWN = [
  'method', 'url', 'headers', 'destination', 'referrer', 'referrerPolicy', 'mode', 'credentials',
  'cache', 'redirect', 'integrity', 'keepalive', 'isReloadNavigation', 'isHistoryNavigation',
  'signal',
];
defineBody(Request, (value) => stateOf(value));
defineInterface(Request, [...SHOWN, 'clone', 'duplex', 'body', 'bodyUsed']);
defineClone(Request, null);

export { stateOf as requestOf };

function createState(url) {
  return {
    url,
    method: 'GET',
    headers: new HeaderList(),
    referrer: 'about:client',
    referrerPolicy: '',
    mode: 'cors',
    credentials: 'same-origin',
    cache: 'default',
    redirect: 'follow',
    integrity: '',
    keepalive: false,
    signal: undefined,
    body: null,
  };
}

function copyState(state) {
  return { ...state, headers: new HeaderList(state.headers), signal: undefined, body: null };
}

function checkedUrl(text) {
  const url = parseUrl(text);
  if (url.username || url.password) {
    throw new TypeError(`Request cannot be constructed from a URL that includes credentials: ${text}`);
  }
  return url;
}

function applyOptions(state, options) {
  const { referrer, method } = options;
  if (referrer !== undefined) state.referrer = toReferrer(referrer);
  if (options.mode === 'navigate') throw failure('Request constructor', 'invalid request mode navigate.');
  for (const name of ['referrerPolicy', 'mode', 'credentials', 'cache', 'redirect', 'integrity', 'keepalive']) {
    if (options[name] !== undefined) state[name] = options[name];
    if (name === 'cache' && state.cache === 'only-if-cached' && state.mode !== 'same-origin') {
      throw new TypeError("'only-if-cached' can be set only with 'same-origin' mode");
    }
  }
  if (method !== undefined) state.method = checkedMethod(method);
}

function toReferrer(referrer) {
  if (referrer === '') return '';
  let url;
  try {
    url = new URL(referrer);
  } catch (cause) {
    throw new TypeError(`Referrer "${referrer}" is not a valid URL.`, { cause });
  }
  return url.protocol === 'about:' && url.hostname === 'client' ? 'about:client' : url.href;
}

function checkedMethod(method) {
  if (!isToken(method)) throw new TypeError(`'${method}' is not a valid HTTP method.`);
  const upper = method.toUpperCase();
  if (FORBIDDEN.includes(upper)) throw new TypeError(`'${method}' HTTP method is unsupported.`);
  return NORMALIZED.includes(upper) ? upper : method;
}

/** Aborts a controller once a signal aborts. The signal doesn't keep the controller alive. */
function follow(controller, signal) {
  if (typeof signal.aborted !== 'boolean' || typeof signal.addEventListener !== 'function') {
    throw new TypeError("Failed to construct 'Request': member signal is not of type AbortSignal.");
  }
  if (signal.aborted) {
    controller.abort(signal.reason);
    return;
  }
  const own = new WeakRef(controller.signal);
  controllers.set(controller.signal, controller);
  signal.addEventListener('abort', () => {
    const followed = own.deref();
    if (followed !== undefined) controllers.get(followed).abort(signal.reason);
  }, { once: true });
}

const controllers = new WeakMap();
