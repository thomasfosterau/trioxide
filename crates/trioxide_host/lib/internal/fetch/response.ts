// Response (Fetch Standard §5.5).

import {
  cloneBody, defineBody, extractBody, isRead, isUnusable, toBodyInit,
} from 'internal/fetch/body';
import { HeaderList, createHeaders, fill, headersOf, toHeadersInit } from 'internal/fetch/headers';
import {
  failure, illegalInvocation, requireArguments, requireDictionary, toByteString,
  toUSVString, toUnsignedShort,
} from 'internal/fetch/webidl';
import { INTERNAL, custom, defineClone, defineInterface } from 'internal/streams/common';

const NULL_BODY = [101, 204, 205, 304];
export const REDIRECTS = [301, 302, 303, 307, 308];

const NO_OPTIONS = { headers: undefined, status: 200, statusText: '' };

/** What a target's own options for a response, if it has any, add to the response's state. */
let extend = () => undefined;
export function setExtension(callback) {
  extend = callback;
}

/** Web IDL's `ResponseInit`. */
function toResponseInit(init) {
  if (init == null) return NO_OPTIONS;
  requireDictionary(init);
  let { headers } = init;
  if (headers !== undefined) headers = toHeadersInit(headers, undefined, 'undefined.headers');
  let { status } = init;
  status = status === undefined ? 200 : toUnsignedShort(status);
  let { statusText } = init;
  statusText = statusText === undefined ? '' : toByteString(statusText, undefined, 'undefined.statusText');
  return { headers, status, statusText, extension: extend(init, status) };
}

/** "A response". */
export class ResponseState {
  type = 'default';
  status = 200;
  statusText = '';
  headers = new HeaderList();
  urls = [];
  body = null;
  /** Why there is none, if its type is `error`. */
  error = undefined;
  webSocket = undefined;
  cf = undefined;
  encodeBody = undefined;
}

let stateOf;
let publicHeadersOf;

export class Response {
  #state;
  #headers;

  static {
    stateOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#state in value)) throw illegalInvocation();
      return value.#state;
    };
    publicHeadersOf = (value) => value.#headers;
  }

  static error() {
    return createResponse(emptyState('error'), 'immutable');
  }

  static json(data, init = {}) {
    requireArguments(arguments.length, 1, 'Response.json');
    const options = init === null ? null : toResponseInit(init);
    const text = JSON.stringify(data);
    if (text === undefined) throw new TypeError('Value is not JSON serializable');
    const { body } = extractBody(text);
    const response = createResponse(new ResponseState(), 'response');
    initialize(response, options, body, 'application/json');
    return response;
  }

  static redirect(url, status = 302) {
    requireArguments(arguments.length, 1, 'Response.redirect');
    const text = toUSVString(url);
    const code = toUnsignedShort(status);
    const location = parseUrl(text);
    if (!REDIRECTS.includes(code)) throw new RangeError(`Invalid status code ${code}`);
    const state: ResponseState = new ResponseState();
    state.status = Number(code);
    state.headers.append('location', location.href);
    return createResponse(state, 'immutable');
  }

  constructor(body = null, init = {}) {
    if (body === INTERNAL) {
      const { state, guard } = init;
      this.#state = state;
      this.#headers = createHeaders(state.headers, guard);
      return;
    }
    const content = body === null ? null : toBodyInit(body);
    const options = toResponseInit(init);
    const state: ResponseState = new ResponseState();
    this.#state = state;
    this.#headers = createHeaders(state.headers, 'response');
    if (content === null) {
      initialize(this, options, null, null);
    } else {
      const extracted = extractBody(content, false, true);
      initialize(this, options, extracted.body, extracted.type);
    }
  }

  get type() {
    const state: ResponseState = stateOf(this);
    return state.type;
  }

  get url() {
    const state: ResponseState = stateOf(this);
    const url = state.urls.at(-1);
    return url === undefined ? '' : withoutHash(url);
  }

  get redirected() {
    const state: ResponseState = stateOf(this);
    return state.urls.length > 1;
  }

  get status() {
    const state: ResponseState = stateOf(this);
    return state.status;
  }

  get ok() {
    const state: ResponseState = stateOf(this);
    return state.status >= 200 && state.status <= 299;
  }

  get statusText() {
    const state: ResponseState = stateOf(this);
    return state.statusText;
  }

  get headers() {
    stateOf(this);
    return this.#headers;
  }

  get body() {
    const state: ResponseState = stateOf(this);
    return state.body?.stream ?? null;
  }

  get bodyUsed() {
    const state: ResponseState = stateOf(this);
    return isRead(state.body);
  }

  clone() {
    const state: ResponseState = stateOf(this);
    if (isUnusable(state.body)) throw failure('Response.clone', 'Body has already been consumed.');
    const body = state.body === null ? null : cloneBody(state.body);
    const copy: ResponseState = new ResponseState();
    copy.type = state.type;
    copy.status = state.status;
    copy.statusText = state.statusText;
    copy.headers = new HeaderList(state.headers);
    copy.urls = [...state.urls];
    copy.body = body;
    copy.error = state.error;
    copy.webSocket = state.webSocket;
    copy.cf = state.cf;
    copy.encodeBody = state.encodeBody;
    return createResponse(copy, headersOf(this.#headers).guard);
  }

  [custom](depth, options, inspect) {
    const { status, statusText, headers, body, bodyUsed, ok, redirected, type, url } = this;
    const properties = { status, statusText, headers, body, bodyUsed, ok, redirected, type, url };
    return `Response ${inspect(properties, { ...options, depth: options.depth ?? 2 })}`;
  }
}
export { stateOf as responseOf };
defineBody(Response, (value) => stateOf(value));
defineInterface(Response, [
  'type', 'url', 'status', 'ok', 'redirected', 'statusText', 'headers', 'clone', 'body', 'bodyUsed',
]);
defineClone(Response, null);
for (const name of ['json', 'redirect', 'error']) Object.defineProperty(Response, name, { enumerable: true });

export function createState(status, statusText, headers, urls, body) {
  const state: ResponseState = new ResponseState();
  state.status = Number(status);
  state.statusText = String(statusText);
  state.headers = headers;
  state.urls = urls;
  state.body = body;
  return state;
}

/** The state of a response of a type that shows nothing. */
export function emptyState(type: string) {
  const state: ResponseState = new ResponseState();
  state.type = type;
  state.status = 0;
  return state;
}

/** The public object of a response. */
export function createResponse(state, guard) {
  return new Response(INTERNAL, { state, guard });
}

export function parseUrl(text) {
  try {
    return new URL(text);
  } catch (cause) {
    throw new TypeError(`Failed to parse URL from ${text}`, { cause });
  }
}

function withoutHash({ href, hash }) {
  return href.slice(0, href.length - hash.length).replace(/#$/, '');
}

function initialize(response, init, body, type) {
  const { status, statusText, headers, extension } = init;
  const state: ResponseState = stateOf(response);
  if (extension !== undefined) {
    state.cf = extension.cf;
    state.encodeBody = extension.encodeBody;
    state.webSocket = extension.webSocket;
  }
  if (!(state.webSocket && status === 101) && (status < 200 || status > 599)) {
    throw new RangeError('init["status"] must be in the range of 200 to 599, inclusive.');
  }
  if (statusText !== '' && !/^[\t\u0020-\u007e\u0080-\u00ff]*$/.test(statusText)) throw new TypeError('Invalid statusText');
  state.status = Number(status);
  state.statusText = String(statusText);
  if (headers !== undefined) fill(headersOf(publicHeadersOf(response)), headers);
  if (body === null) return;
  if (NULL_BODY.includes(status)) {
    throw failure('Response constructor', `Invalid response status code ${status}`);
  }
  state.body = body;
  if (type !== null && !state.headers.has('content-type')) state.headers.append('content-type', type);
}
