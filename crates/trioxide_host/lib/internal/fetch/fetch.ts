// The global `fetch` (Fetch Standard §4 and §5.6), without what only browsers have: a page's
// origin and so CORS, cookies, the cache and service workers.

import { Body, extractBody, readBytes } from 'internal/fetch/body';
import { send } from 'internal/fetch/client';
import { HeaderList } from 'internal/fetch/headers';
import { parseType, serializeType } from 'internal/fetch/mime';
import { Request, RequestState, copyState, requestOf } from 'internal/fetch/request';
import { REDIRECTS, ResponseState, createResponse, createState, emptyState } from 'internal/fetch/response';
import { provided } from 'internal/optional';
import { ReadableStream, readableOf } from 'internal/streams/readable';
import { decoder } from 'native:decode';
import { digest } from 'native:digest';
import { define_global } from 'native:global';

const BLOCKED_PORTS = [
  1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
  103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
  512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
  995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
  6669, 6679, 6697, 10080,
].map(String);
const NULL_BODY = [101, 204, 205, 304];
const BODY_HEADERS = ['content-encoding', 'content-language', 'content-location', 'content-type', 'content-length'];
const CONDITIONAL = ['if-modified-since', 'if-none-match', 'if-unmodified-since', 'if-match', 'if-range'];
const MAX_REDIRECTS = 20;
const MAX_CODINGS = 5;

const isHttp = (url) => url.protocol === 'http:' || url.protocol === 'https:';
const isSameOrigin = (one, other) => one.protocol === other.protocol && one.host === other.host;

/** "A network error": why there is no response. */
function networkError(reason = undefined) {
  const error = reason instanceof Error ? reason : new Error(reason);
  const response: ResponseState = emptyState('error');
  response.error = error;
  return response;
}

const { fetch } = {
  fetch(input, init = undefined) {
    return start(input, init).catch((error) => {
      throw error;
    });
  },
};
define_global('fetch', fetch, true);

function start(input, init) {
  const { promise, resolve, reject } = Promise.withResolvers();
  let request;
  try {
    request = requestOf(new Request(input, init));
  } catch (error) {
    reject(error);
    return promise;
  }
  const { ownSignal: signal, body } = request;
  if (signal.aborted) {
    reject(signal.reason);
    cancel(body, signal.reason);
    return promise;
  }
  const run = new Run(request);
  signal.addEventListener('abort', () => {
    run.abort(signal.reason);
    reject(signal.reason);
    cancel(body, signal.reason);
  }, { once: true });
  run.start().then(({ response, reason }) => {
    if (reason !== undefined) reject(reason);
    else if (response.type === 'error') reject(new TypeError('fetch failed', { cause: response.error }));
    else resolve(createResponse(response, 'immutable'));
  });
  return promise;
}

/** Gives a body up that is still to be read. */
function cancel(body, reason) {
  if (body === null || readableOf(body.stream).state !== 'readable') return;
  body.stream.cancel(reason).catch((error) => {
    // Something else reads it.
    if (error.code !== 'ERR_INVALID_STATE') throw error;
  });
}

/** One call of fetch, over its redirects. */
class Run {
  #request;
  #urls;
  #redirects = 0;
  /** `basic`, `cors` or `opaque`: what the program gets to see. */
  #tainting = 'basic';
  /** Set once the program doesn't want the response any more. */
  #reason;
  #exchange;
  #controller;
  #response;
  #isReported = false;
  /** Lets go of a response's body. */
  #discard;
  /** When things happened, if the program has a timeline for it */
  #timing = timingInfo();

  constructor(request) {
    this.#urls = [request.url];
    const own: RequestState = copyState(request);
    own.body = request.body;
    this.#request = own;
    const { headers } = own;
    if (!headers.has('accept')) headers.append('accept', '*/*');
    if (!headers.has('accept-language')) headers.append('accept-language', '*');
  }

  get #url() {
    return this.#urls.at(-1);
  }

  /** The response to show the program, or the `reason` that there is none. */
  async start() {
    let response;
    try {
      response = await this.#fetch();
    } catch (error) {
      response = networkError(error);
    }
    if (this.#reason !== undefined) return { reason: this.#reason };
    if (response.type === 'error') return { response };
    response.type = this.#tainting;
    if (response.urls.length === 0) response.urls = [...this.#urls];
    if (this.#request.method === 'HEAD' || NULL_BODY.includes(response.status)) response.body = null;
    if (this.#tainting === 'opaque') response = emptyState('opaque');
    if (this.#request.integrity) response = await this.#verify(response);
    this.#response = response;
    // A body with a hash was read already.
    if (response.body === null || this.#request.integrity) this.#report();
    return { response };
  }

  /** Adds the response to the timeline, once all of it is there. */
  #report() {
    const [url] = this.#urls;
    const info = this.#timing;
    if (info === undefined || this.#response === undefined || this.#isReported) return;
    const { type } = this.#response;
    if (!isHttp(url) || type === 'error' || type === 'opaque') return;
    this.#isReported = true;
    queueMicrotask(() => {
      info.endTime = performance.now();
      provided('markResourceTiming')(info, url.href, 'fetch', globalThis, '');
    });
  }

  abort(reason) {
    if (this.#reason !== undefined) return;
    this.#reason = reason;
    this.#exchange?.abort(reason);
    this.#fail(reason);
  }

  /** Ends the body that the program reads. */
  #fail(reason) {
    if (this.#controller === undefined) return;
    if (readableOf(this.#controller.stream).state === 'readable') this.#controller.controller.error(reason);
  }

  async #verify(response) {
    if (response.body === null) return networkError();
    let bytes;
    try {
      bytes = await readBytes(response.body.stream.getReader());
    } catch (error) {
      return networkError(error);
    }
    if (!matches(bytes, this.#request.integrity)) return networkError('integrity mismatch');
    response.body = extractBody(bytes).body;
    return response;
  }

  /** "Main fetch", once for each redirect. */
  async #fetch() {
    const { mode, redirect } = this.#request;
    const url = this.#url;
    if (isHttp(url) && BLOCKED_PORTS.includes(url.port)) return networkError('bad port');
    this.#updateReferrer();
    if ((isSameOrigin(url, this.#urls[0]) && this.#tainting === 'basic') || url.protocol === 'data:') {
      this.#tainting = 'basic';
      // `await` here and below: a job less than a promise takes that is returned.
      return await this.#fetchScheme();
    }
    if (mode === 'same-origin') return networkError('request mode cannot be "same-origin"');
    if (mode === 'no-cors') {
      if (redirect !== 'follow') {
        return networkError('redirect mode cannot be "follow" for "no-cors" request');
      }
      this.#tainting = 'opaque';
      return this.#fetchScheme();
    }
    if (!isHttp(url)) return networkError('URL scheme must be a HTTP(S) scheme');
    this.#tainting = 'cors';
    return this.#fetchHttp();
  }

  async #fetchScheme() {
    switch (this.#url.protocol) {
      case 'about:':
        return networkError('about scheme is not supported');
      case 'blob:':
        return readBlobUrl(this.#url, this.#request);
      case 'data:':
        return readDataUrl(this.#url) ?? networkError('failed to fetch the data URL');
      case 'file:':
        return networkError('not implemented... yet...');
      case 'http:':
      case 'https:':
        return this.#fetchHttp();
      default:
        return networkError('unknown scheme');
    }
  }

  /** "HTTP fetch". */
  async #fetchHttp() {
    const response = await this.#exchangeOnce();
    if (response.type === 'error' || !REDIRECTS.includes(response.status)) return response;
    const { redirect } = this.#request;
    if (redirect === 'manual') return response;
    this.#discard();
    if (redirect === 'error') return networkError('unexpected redirect');
    return this.#follow(response);
  }

  /** "HTTP-redirect fetch". */
  async #follow(response) {
    const request: RequestState = this.#request;
    let url;
    try {
      url = locationOf(response, this.#url);
    } catch (error) {
      return networkError(error);
    }
    if (url === undefined) return response;
    if (!isHttp(url)) return networkError('URL scheme must be a HTTP(S) scheme');
    if (this.#redirects === MAX_REDIRECTS) return networkError('redirect count exceeded');
    this.#redirects++;
    const hasCredentials = Boolean(url.username || url.password);
    if (request.mode === 'cors' && hasCredentials && !isSameOrigin(url, this.#urls[0])) {
      return networkError('cross origin not allowed for request mode "cors"');
    }
    if (this.#tainting === 'cors' && hasCredentials) {
      return networkError('URL cannot contain credentials for request mode "cors"');
    }
    const { status } = response;
    if (status !== 303 && request.body !== null && request.body.source === null) return networkError();
    const isGet = request.method === 'GET' || request.method === 'HEAD';
    if (((status === 301 || status === 302) && request.method === 'POST') || (status === 303 && !isGet)) {
      request.method = 'GET';
      request.body = null;
      for (const name of BODY_HEADERS) request.headers.delete(name);
    }
    if (!isSameOrigin(this.#url, url)) {
      for (const name of ['authorization', 'proxy-authorization', 'cookie', 'host']) request.headers.delete(name);
    }
    if (request.body !== null) request.body = extractBody(request.body.source).body;
    this.#urls.push(url);
    const timing = this.#timing;
    if (timing !== undefined) {
      timing.redirectEndTime = performance.now();
      timing.postRedirectStartTime = timing.redirectEndTime;
      timing.redirectStartTime ||= timing.startTime;
    }
    const policy = policyOf(response.headers);
    if (policy !== undefined) request.referrerPolicy = policy;
    return this.#fetch();
  }

  /** "Determine request's referrer" (Referrer Policy §8.3). */
  #updateReferrer() {
    const request: RequestState = this.#request;
    if (!URL.canParse(request.referrer) || request.referrer === 'about:client') {
      request.referrer = '';
      return;
    }
    const source = new URL(request.referrer);
    if (!isHttp(source)) {
      request.referrer = '';
      return;
    }
    source.username = '';
    source.password = '';
    source.hash = '';
    const origin = `${source.origin}/`;
    const full = source.href.length > 4096 ? origin : source.href;
    const isSame = isSameOrigin(source, this.#url);
    const isDowngrade = isTrustworthy(source) && !isTrustworthy(this.#url);
    request.referrer = {
      'no-referrer': '',
      'no-referrer-when-downgrade': isDowngrade ? '' : full,
      'same-origin': isSame ? full : '',
      origin,
      'strict-origin': isDowngrade ? '' : origin,
      'origin-when-cross-origin': isSame ? full : origin,
      'strict-origin-when-cross-origin': isSame ? full : isDowngrade ? '' : origin,
      'unsafe-url': full,
    }[request.referrerPolicy || 'strict-origin-when-cross-origin'];
  }

  /** The headers of a request, with those that come from its other members. */
  #headers() {
    const { method, body, referrer, mode, cache } = this.#request;
    const headers = new HeaderList(this.#request.headers);
    const add = (name, value) => {
      if (!headers.has(name)) headers.append(name, value);
    };
    const length = body === null ? undefined : body.length;
    if (length != null) headers.append('content-length', `${length}`);
    else if (body === null && (method === 'POST' || method === 'PUT')) headers.append('content-length', '0');
    if (referrer) headers.append('referer', referrer);
    headers.set('sec-fetch-mode', mode);
    add('user-agent', 'node');
    const isFresh = cache === 'no-store' || cache === 'reload'
      || (cache === 'default' && CONDITIONAL.some((name) => headers.has(name)));
    if (isFresh) {
      add('pragma', 'no-cache');
      add('cache-control', 'no-cache');
    } else if (cache === 'no-cache') {
      add('cache-control', 'max-age=0');
    }
    if (headers.has('range')) headers.append('accept-encoding', 'identity');
    add('accept-encoding', this.#url.protocol === 'https:' ? 'br, gzip, deflate' : 'gzip, deflate');
    headers.delete('host');
    return headers;
  }

  /** "HTTP-network fetch". */
  async #exchangeOnce() {
    const { method, body } = this.#request;
    const url = this.#url;
    let exchange;
    let received;
    try {
      exchange = send({
        url,
        method,
        headers: Object.entries(this.#headers().toObject()),
        body: body === null ? null : body.stream,
        onStart: () => {
          if (this.#timing !== undefined) startExchange(this.#timing);
        },
      });
      this.#exchange = exchange;
      received = await exchange.response;
    } catch (error) {
      return networkError(error);
    }
    if (this.#timing !== undefined) this.#timing.finalNetworkResponseStartTime = performance.now();
    const { status, statusText, headers: raw, body: incoming } = received;
    const headers = new HeaderList();
    for (let i = 0; i < raw.length; i += 2) headers.append(raw[i].toLowerCase(), raw[i + 1]);
    const state: ResponseState = createState(status, statusText, headers, [...this.#urls], null);
    this.#discard = () => incoming.discard();
    const willFollow = this.#request.redirect === 'follow' && REDIRECTS.includes(status) && headers.has('location');
    if (willFollow || method === 'HEAD' || NULL_BODY.includes(status)) {
      if (!willFollow) incoming.discard();
      return state;
    }
    if (status === 407) return networkError('proxy authentication required');
    let next;
    try {
      next = decoded(incoming, codingsOf(headers), this.#timing);
    } catch (error) {
      exchange.abort(error);
      return networkError(error);
    }
    state.body = new Body(this.#stream(exchange, next));
    return state;
  }

  #stream(exchange, next) {
    let own;
    const stream = new ReadableStream({
      type: 'bytes',
      start: (controller) => {
        own = controller;
      },
      pull: async (controller) => {
        while (this.#reason === undefined) {
          let bytes;
          try {
            bytes = await next();
          } catch (error) {
            exchange.abort(error);
            if (this.#reason === undefined) this.#fail(new TypeError('terminated', { cause: error }));
            return;
          }
          if (this.#reason !== undefined || readableOf(stream).state !== 'readable') return;
          if (bytes === undefined) {
            controller.close();
            controller.byobRequest?.respond(0);
            this.#report();
            return;
          }
          if (this.#timing !== undefined) this.#timing.decodedBodySize += bytes.byteLength;
          if (bytes.byteLength > 0) controller.enqueue(bytes);
          if (bytes.byteLength > 0 && controller.desiredSize <= 0) return;
        }
      },
      cancel: async (reason) => {
        this.#reason ??= reason;
        exchange.abort(reason);
      },
    });
    this.#controller = { stream, controller: own };
    return stream;
  }
}

function isTrustworthy({ protocol, hostname }) {
  return protocol === 'https:' || protocol === 'data:' || hostname === 'localhost'
    || hostname.endsWith('.localhost') || hostname === '[::1]' || /^127\.\d+\.\d+\.\d+$/.test(hostname);
}

function policyOf(headers) {
  const policies = (headers.get('referrer-policy') ?? '').split(',').map((policy) => policy.trim().toLowerCase());
  return policies.findLast((policy) => [
    'no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin', 'strict-origin',
    'origin-when-cross-origin', 'strict-origin-when-cross-origin', 'unsafe-url',
  ].includes(policy));
}

/** Where a redirect leads. */
function locationOf({ headers }, from) {
  let location = headers.get('location');
  if (location === null) return undefined;
  if (/[^\u0020-\u007e]/.test(location)) {
    location = new TextDecoder().decode(Uint8Array.from(location, (char) => char.charCodeAt(0)));
  }
  const url = new URL(location, from);
  if (!url.hash) url.hash = from.hash;
  return url;
}

/** The decoders that a response's `Content-Encoding` asks for, in the order to use them. */
function codingsOf(headers) {
  const codings = headers.get('content-encoding')?.toLowerCase().split(',') ?? [];
  if (codings.length > MAX_CODINGS) {
    throw new Error(
      `too many content-encodings in response: ${codings.length}, maximum allowed is ${MAX_CODINGS}`,
    );
  }
  const decoders = codings.reverse().map((coding) => decoder(coding.trim()));
  return decoders.includes(undefined) ? [] : decoders;
}

/** The "fetch timing info" of a fetch that starts now, if `performance` can report it. */
function timingInfo() {
  if (provided('markResourceTiming') === undefined) return undefined;
  const startTime = performance.now();
  return {
    startTime,
    redirectStartTime: 0,
    redirectEndTime: 0,
    postRedirectStartTime: startTime,
    finalServiceWorkerStartTime: 0,
    finalNetworkResponseStartTime: 0,
    finalNetworkRequestStartTime: 0,
    endTime: 0,
    encodedBodySize: 0,
    decodedBodySize: 0,
    finalConnectionTimingInfo: null,
  };
}

/** Like undici's it doesn't say how long it took to connect. */
function startExchange(timing) {
  const { postRedirectStartTime: time } = timing;
  timing.finalConnectionTimingInfo = {
    domainLookupStartTime: time,
    domainLookupEndTime: time,
    connectionStartTime: time,
    connectionEndTime: time,
    secureConnectionStartTime: time,
    ALPNNegotiatedProtocol: undefined,
  };
  timing.finalNetworkRequestStartTime = performance.now();
}

/** A function that gives a body's next bytes. */
function decoded(incoming, decoders, timing) {
  return async () => {
    let bytes = await incoming.next();
    if (bytes === undefined) return undefined;
    if (timing !== undefined) timing.encodedBodySize += bytes.byteLength;
    for (const decode of decoders) {
      bytes = decode(bytes);
      if (typeof bytes === 'string') throw decodingError(bytes);
    }
    return bytes;
  };
}

function decodingError(message) {
  const [errno, code] = message === 'Decompression failed'
    ? [-2, 'ERR__ERROR_FORMAT_PADDING_1'] : [-3, 'Z_DATA_ERROR'];
  return Object.assign(new Error(message), { errno, code });
}

function isHexDigit(byte) {
  return (byte >= 48 && byte <= 57) || (byte >= 65 && byte <= 70) || (byte >= 97 && byte <= 102);
}

/** The bytes of a text, whose percent signs can start an encoded one. */
function percentDecode(text) {
  const input = new TextEncoder().encode(text);
  let length = 0;
  for (let i = 0; i < input.length; i++) {
    let byte = input[i];
    if (byte === 37 && isHexDigit(input[i + 1]) && isHexDigit(input[i + 2])) {
      byte = parseInt(String.fromCharCode(input[i + 1], input[i + 2]), 16);
      i += 2;
    }
    input[length++] = byte;
  }
  return input.slice(0, length);
}

/** The response that a `data:` URL is (Fetch Standard §6), or nothing if it's malformed. */
function readDataUrl({ href, hash }) {
  const text = href.slice('data:'.length, href.length - hash.length).replace(hash === '' ? /#$/ : /$^/, '');
  const comma = text.indexOf(',');
  if (comma === -1) return undefined;
  let type = text.slice(0, comma).replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, '');
  let bytes = percentDecode(text.slice(comma + 1));
  const base64 = /; *base64$/i.exec(type);
  if (base64 !== null) {
    try {
      const binary = atob(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(''));
      bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));
    } catch {
      return undefined;
    }
    type = type.slice(0, base64.index);
  }
  if (type.startsWith(';')) type = `text/plain${type}`;
  const headers = new HeaderList();
  headers.append('content-type', serializeType(parseType(type) ?? parseType('text/plain;charset=US-ASCII')));
  return createState(200, 'OK', headers, [], extractBody(bytes).body);
}

/** The response that a `blob:` URL is (Fetch Standard §4.2). */
function readBlobUrl(url, { method, headers }) {
  if (url.search !== '') return networkError('NetworkError when attempting to fetch resource.');
  const blob = provided('objectUrls')?.resolve(url);
  if (method !== 'GET' || blob === undefined) return networkError('invalid method');
  const { size, type } = blob;
  const range = headers.get('range');
  const own = new HeaderList();
  const respond = (body, status, statusText) => {
    own.set('content-length', `${body.size}`);
    own.set('content-type', type);
    return createState(status, statusText, own, [], extractBody(body).body);
  };
  if (range === null) return respond(blob, 200, 'OK');
  const match = /^bytes[\t ]*=[\t ]*(\d*)[\t ]*-[\t ]*(\d*)$/.exec(range);
  if (match === null || match[1] + match[2] === '') return networkError('failed to fetch the data URL');
  const isSuffix = match[1] === '';
  const start = isSuffix ? Math.max(size - match[2], 0) : Number(match[1]);
  const end = isSuffix || match[2] === '' ? size - 1 : Math.min(match[2], size - 1);
  if (!isSuffix && match[2] !== '' && start > match[2]) return networkError('failed to fetch the data URL');
  if (start >= size) return networkError('Range start is greater than the blob\'s size.');
  own.set('content-range', `bytes ${start}-${end}/${size}`);
  return respond(blob.slice(start, end + 1, type), 206, 'Partial Content');
}

/** Whether bytes have one of the hashes of `integrity`, the strongest that it lists
 * (Subresource Integrity §3.3). */
function matches(bytes, integrity) {
  const hashes = integrity.split(/[\t\n\f\r ]+/)
    .map((token) => /^(sha256|sha384|sha512)-([\w+/-]+={0,2})(?:\?[!-~]*)?$/i.exec(token))
    .filter((match) => match !== null)
    .map(([, algorithm, hash]) => [algorithm.toLowerCase(), hash]);
  if (hashes.length === 0) return true;
  const strongest = hashes.map(([algorithm]) => algorithm).sort().at(-1);
  const actual = btoa(String.fromCharCode(...digest(strongest, bytes))).replace(/=+$/, '');
  return hashes.some(([algorithm, hash]) => (
    algorithm === strongest
      && hash.replace(/=+$/, '').replaceAll('-', '+').replaceAll('_', '/') === actual
  ));
}
