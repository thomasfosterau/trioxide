// What passes between a program that runs as a Cloudflare Worker and the JavaScript around it, whose
// objects are the engine's. Values are copied, as `structuredClone` does, and requests, responses
// and streams are made anew on the other side. What can't be copied is a proxy there: bindings,
// functions and everything else with a life of its own.
//
// A handle stands for an object of the engine's (`native:workers`).

import { blobOf, createBlob } from 'internal/blob';
import { Body, isUnusable } from 'internal/fetch/body';
import { FormData, isFormData } from 'internal/fetch/formdata';
import { HeaderList, Headers, HeadersState, createHeaders, fill, headersOf } from 'internal/fetch/headers';
import { Request, createRequest, requestOf } from 'internal/fetch/request';
import { Response, createResponse, createState, responseOf, setExtension } from 'internal/fetch/response';
import { ReadableStream, readableOf } from 'internal/streams/readable';
import { WritableStream } from 'internal/streams/writable';
import { BASES, RpcTarget } from 'internal/workers/bases';
import {
  apply, construct, create_array, create_class, create_function, create_object, engine, entries, get, has,
  headers, items, kind, listen, module, read_bytes, remove, set, write_bytes,
} from 'native:workers';

const engineGlobal = engine();

/** One of the engine's globals. */
export const global = (name) => get(engineGlobal, name);

const make = (name, ...args) => construct(global(name), args);

/** Calls a method of an object of the engine's with values and handles for it. */
export const invoke = (object, name, ...args) => apply(get(object, name), object, args);

let environment;
/** The Worker's settings and bindings, the same object each time. */
export const bindings = () => environment ??= toProgram(get(module(), 'env'));

/** The handles of proxies, of streams that nothing has read from yet, and of functions. */
const handles = new WeakMap();

const isObject = (value) => (typeof value === 'object' && value !== null) || typeof value === 'function';

// From the engine.

const ERRORS = { Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError };

const VIEWS = {
  BigInt64Array, BigUint64Array, DataView, Float32Array, Float64Array, Int16Array, Int32Array, Int8Array,
  Uint16Array, Uint32Array, Uint8ClampedArray,
};

/** The program's value for one of the engine's. `seen` has those of an object's parts, by handle. */
export function toProgram(value, seen = undefined) {
  if (!isObject(value)) return value;
  const name = kind(value);
  switch (name) {
    case 'array': return copyArray(value, seen ?? []);
    case 'object': return copyObject(value, seen ?? []);
    case 'Promise': return toPromise(value);
    case 'Error': return toError(value);
    case 'ArrayBuffer': return read_bytes(value).buffer;
    case 'Uint8Array': return read_bytes(value);
    case 'Date': return new Date(invoke(value, 'getTime'));
    case 'RegExp': return new RegExp(get(value, 'source'), get(value, 'flags'));
    case 'Map': return new Map(copyArray(invoke(global('Array'), 'from', value), seen ?? []));
    case 'Set': return new Set(copyArray(invoke(global('Array'), 'from', value), seen ?? []));
    case 'URL': return new URL(get(value, 'href'));
    case 'URLSearchParams': return new URLSearchParams(invoke(value, 'toString'));
    case 'Headers': return createHeaders(toHeaderList(value), 'none');
    case 'Request': return toRequest(value);
    case 'Response': return toResponse(value);
    case 'ReadableStream': return remember(value, () => toStream(value, undefined));
    case 'WritableStream': return remember(value, () => toWritableStream(value));
    case 'Blob': return toBlob(value);
    case 'File': {
      const options = { type: get(value, 'type'), lastModified: get(value, 'lastModified') };
      return new File([toBlob(value)], get(value, 'name'), options);
    }
    case 'FormData': return toFormData(value);
    default:
      if (name in VIEWS) return new VIEWS[name](read_bytes(value).buffer);
      return toProxy(value, name === 'function');
  }
}

function copyArray(array, seen) {
  const known = findSeen(array, seen);
  if (known !== undefined) return known;
  const copy = [];
  seen.push(array, copy);
  for (const item of items(array)) copy.push(toProgram(item, seen));
  return copy;
}

function copyObject(object, seen) {
  const known = findSeen(object, seen);
  if (known !== undefined) return known;
  const copy = {};
  seen.push(object, copy);
  const own = entries(object);
  for (let at = 0; at < own.length; at += 2) copy[own[at]] = toProgram(own[at + 1], seen);
  return copy;
}

/** What an object was copied to that is in it more than once. */
function findSeen(object, seen) {
  // Only what is inside of something can be.
  if (seen.length < 2) return undefined;
  const same = get(global('Object'), 'is');
  for (let at = 0; at < seen.length; at += 2) {
    if (apply(same, undefined, [seen[at], object])) return seen[at + 1];
  }
  return undefined;
}

function toPromise(promise) {
  return new Promise((resolve, reject) => {
    listen(promise, (value) => {
      try {
        resolve(toProgram(value));
      } catch (error) {
        reject(error);
      }
    }, (reason) => reject(toProgram(reason)));
  });
}

function toError(error) {
  const name = String(get(error, 'name'));
  const message = String(get(error, 'message'));
  if (invoke(global('Object'), 'is', get(error, 'constructor'), global('DOMException'))) {
    return new DOMException(message, name);
  }
  const Class = name in ERRORS ? ERRORS[name] : Error;
  const copy = has(error, 'cause') ? new Class(message, { cause: toProgram(get(error, 'cause')) }) : new Class(message);
  if (copy.name !== name) Object.defineProperty(copy, 'name', { value: name, configurable: true, writable: true });
  return copy;
}

function toHeaderList(object) {
  const list = new HeaderList();
  fill(new HeadersState(list, 'none'), headers(object));
  return list;
}

function toRequest(request) {
  const body = get(request, 'body');
  const own = createRequest(
    get(request, 'method'),
    get(request, 'url'),
    toHeaderList(get(request, 'headers')),
    get(request, 'redirect'),
    body === null ? null : new Body(toStream(body, 'bytes')),
  );
  let cf = get(request, 'cf');
  if (cf !== undefined) {
    let isRead = false;
    Object.defineProperty(own, 'cf', {
      configurable: true,
      enumerable: true,
      get() {
        if (!isRead) cf = toProgram(cf);
        isRead = true;
        return cf;
      },
    });
  }
  return own;
}

function toResponse(response) {
  const body = get(response, 'body');
  const text = get(response, 'url');
  const url = text ? new URL(text) : undefined;
  const state = createState(
    get(response, 'status'),
    get(response, 'statusText'),
    toHeaderList(get(response, 'headers')),
    url === undefined ? [] : get(response, 'redirected') ? [url, url] : [url],
    body === null ? null : new Body(toStream(body, 'bytes')),
  );
  const socket = get(response, 'webSocket');
  if (socket != null) state.webSocket = toProgram(socket);
  return createResponse(state, 'immutable');
}

setExtension(({ cf, encodeBody, webSocket }, status) => {
  if (webSocket && status !== 101) {
    throw new RangeError('Responses with a WebSocket must have status code 101.');
  }
  if (!webSocket && (status < 200 || status > 599)) {
    throw new RangeError('Responses may only be constructed with status codes in the range 200 to 599, inclusive.');
  }
  return { cf, encodeBody, webSocket };
});
for (const [name, read] of [
  ['webSocket', (state) => state.webSocket ?? null],
  ['cf', (state) => state.cf],
]) {
  Object.defineProperty(Response.prototype, name, {
    configurable: true,
    enumerable: true,
    get() {
      return read(responseOf(this));
    },
  });
}

/** A stream that reads from one of the engine's once something reads from it. */
function toStream(object, type) {
  let reader;
  const stream = new ReadableStream({
    type,
    async pull(controller) {
      reader ??= invoke(object, 'getReader');
      const { done, value } = await toPromise(invoke(reader, 'read'));
      if (!done) {
        if (type === undefined || value.byteLength > 0) controller.enqueue(value);
        return;
      }
      controller.close();
      if (type !== undefined) controller.byobRequest?.respond(0);
    },
    async cancel(reason) {
      await toPromise(invoke(reader ?? object, 'cancel', toEngine(reason)));
    },
  }, { highWaterMark: 0 });
  handles.set(stream, object);
  return stream;
}

/** A stream that writes to one of the engine's. */
function toWritableStream(object) {
  let writer;
  const use = (name, ...args) => {
    writer ??= invoke(object, 'getWriter');
    return toPromise(invoke(writer, name, ...args.map((value) => toEngine(value))));
  };
  const stream = new WritableStream({
    write: (chunk) => use('write', chunk),
    close: () => use('close'),
    abort: (reason) => use('abort', reason),
  });
  handles.set(stream, object);
  return stream;
}

function toBlob(blob) {
  return createBlob([new BlobPart(blob)], get(blob, 'type'));
}

/** Bytes in one of the engine's blobs, which are read when something needs them. */
class BlobPart {
  #blob;

  constructor(blob) {
    this.#blob = blob;
  }

  get handle() {
    return this.#blob;
  }

  get length() {
    return get(this.#blob, 'size');
  }

  subarray(from, to) {
    return new BlobPart(invoke(this.#blob, 'slice', from, to));
  }

  async bytes() {
    return new Uint8Array(await toPromise(invoke(this.#blob, 'arrayBuffer')));
  }
}

function toFormData(object) {
  const form = new FormData();
  for (const entry of items(invoke(global('Array'), 'from', object))) {
    const [name, value] = items(entry);
    form.append(name, toProgram(value));
  }
  return form;
}

/** A number for each of the engine's objects that isn't copied, and the program's object by that. */
const numbers = make('WeakMap');
const objects = new Map();
const unused = new FinalizationRegistry((number) => objects.delete(number));
let last = 0;

/** What `create` returns for one of the engine's objects, the same one as long as the program has
 * it, so that it can be compared or a key. */
function remember(object, create) {
  const known = objects.get(invoke(numbers, 'get', object))?.deref();
  if (known !== undefined) return known;
  const own = create();
  last += 1;
  invoke(numbers, 'set', object, last);
  objects.set(last, new WeakRef(own));
  unused.register(own, last);
  return own;
}

export const toProxy = (object, isCallable) => remember(object, () => createProxy(object, isCallable));

function createProxy(object, isCallable) {
  // A proxy can be called if its target can.
  const target = isCallable ? function () {} : {};
  const proxy = new Proxy(target, {
    apply: (_, self, args) => toProgram(call(args, (own) => apply(object, toEngine(self), own))),
    construct: (_, args) => toProgram(call(args, (own) => construct(object, own))),
    get: (_, key) => toProgram(get(object, key)),
    set: (_, key, value) => set(object, key, toEngine(value)),
    has: (_, key) => has(object, key),
    deleteProperty: (_, key) => remove(object, key),
    getPrototypeOf: () => (isCallable ? Function.prototype : Object.prototype),
    ownKeys(own) {
      const keys = items(invoke(global('Object'), 'keys', object));
      return [...new Set([...keys, ...Reflect.ownKeys(own)])];
    },
    getOwnPropertyDescriptor(own, key) {
      const known = Reflect.getOwnPropertyDescriptor(own, key);
      if (known !== undefined || !invoke(global('Object'), 'hasOwn', object, key)) return known;
      return { value: toProgram(get(object, key)), configurable: true, enumerable: true, writable: true };
    },
  });
  handles.set(proxy, object);
  return proxy;
}

/** Calls `action` with the engine's values for `args`. What it did to headers shows in the
 * program's. */
function call(args, action) {
  const own = args.map((value) => toEngine(value));
  const result = action(own);
  for (let at = 0; at < args.length; at++) {
    if (!(args[at] instanceof Headers)) continue;
    const { list, guard } = headersOf(args[at]);
    if (guard === 'immutable') continue;
    list.clear();
    fill(new HeadersState(list, 'none'), headers(own[at]));
  }
  return result;
}

// To the engine.

/** The engine's value for one of the program's. `seen` has those of an object's parts. */
export function toEngine(value, seen = undefined) {
  if (!isObject(value)) return value;
  const known = handles.get(value);
  if (known !== undefined && readableOf(value) === undefined) return known;
  if (typeof value === 'function') return fromFunction(value);
  if (value instanceof Promise) return fromPromise(value);
  if (value instanceof Error) return fromError(value);
  if (value instanceof ArrayBuffer) return get(write_bytes(value), 'buffer');
  if (ArrayBuffer.isView(value)) return fromView(value);
  if (value instanceof Date) return make('Date', value.getTime());
  if (value instanceof RegExp) return make('RegExp', value.source, value.flags);
  if (value instanceof URL) return make('URL', value.href);
  if (value instanceof URLSearchParams) return make('URLSearchParams', value.toString());
  if (value instanceof Headers) return fromHeaderList(headersOf(value).list);
  if (value instanceof Request) return fromRequest(value);
  if (value instanceof Response) return fromResponse(value);
  if (value instanceof AbortSignal) return fromSignal(value);
  if (readableOf(value) !== undefined) return fromStream(value);
  if (blobOf(value) !== undefined) return fromBlob(value);
  if (isFormData(value)) return fromFormData(value);
  if (value instanceof RpcTarget) return construct(fromClass(value.constructor, () => value), []);
  return fromParts(value, seen ?? new Map());
}

/** Arrays, maps, sets, and the properties of anything else. */
function fromParts(value, seen) {
  const known = seen.get(value);
  if (known !== undefined) return known;
  if (Array.isArray(value)) {
    const array = create_array([]);
    seen.set(value, array);
    for (const item of value) invoke(array, 'push', toEngine(item, seen));
    return array;
  }
  if (value instanceof Map) {
    const map = make('Map');
    seen.set(value, map);
    for (const [key, item] of value) invoke(map, 'set', toEngine(key, seen), toEngine(item, seen));
    return map;
  }
  if (value instanceof Set) {
    const own = make('Set');
    seen.set(value, own);
    for (const item of value) invoke(own, 'add', toEngine(item, seen));
    return own;
  }
  const object = create_object([]);
  seen.set(value, object);
  // The engine calls methods on its copy, but they are the program's object's.
  const add = (key, item) => {
    set(object, key, typeof item === 'function' && !handles.has(item) ? asFunction(item, value) : toEngine(item, seen));
  };
  for (const key of Object.keys(value)) add(key, value[key]);
  let prototype = Object.getPrototypeOf(value);
  while (prototype !== null && prototype !== Object.prototype) {
    for (const key of Object.getOwnPropertyNames(prototype)) {
      const { value: method } = Object.getOwnPropertyDescriptor(prototype, key);
      if (key !== 'constructor' && typeof method === 'function' && !has(object, key)) add(key, method);
    }
    prototype = Object.getPrototypeOf(prototype);
  }
  return object;
}

function fromFunction(callback) {
  const own = asFunction(callback, undefined);
  handles.set(callback, own);
  return own;
}

/** A function of the engine's that calls one of the program's, on `object` if that is there. */
function asFunction(callback, object) {
  return create_function((self, args) => {
    try {
      const receiver = object ?? toProgram(self);
      return toEngine(Reflect.apply(callback, receiver, args.map((value) => toProgram(value))));
    } catch (error) {
      throw toEngine(error);
    }
  });
}

/** The engine's class for one of the program's. Each of its instances stands for what `create` returns
 * for the arguments of its constructor. */
export function fromClass(Class, create) {
  const base = Object.keys(BASES).find((name) => Class.prototype instanceof BASES[name]);
  const end = base === undefined ? Object.prototype : BASES[base].prototype;
  const members = new Map();
  for (let own = Class.prototype; own !== null && own !== end; own = Object.getPrototypeOf(own)) {
    for (const [name, { value }] of Object.entries(Object.getOwnPropertyDescriptors(own))) {
      if (name !== 'constructor' && !members.has(name)) members.set(name, typeof value === 'function');
    }
  }
  return create_class(
    get(base === undefined ? engineGlobal : module(), base ?? 'Object'),
    Class.name,
    create_function((_, args) => {
      try {
        return access(create(...args));
      } catch (error) {
        throw toEngine(error);
      }
    }),
    create_array([...members].flat()),
  );
}

/** A function that calls a method of an object, or reads a property if there are no arguments. */
function access(object) {
  return create_function((_, [name, args]) => {
    try {
      if (args === undefined) return toEngine(object[name]);
      return toEngine(Reflect.apply(object[name], object, items(args).map((value) => toProgram(value))));
    } catch (error) {
      throw toEngine(error);
    }
  });
}

function fromPromise(promise) {
  const own = invoke(global('Promise'), 'withResolvers');
  promise.then((value) => toEngine(value)).then(
    (value) => apply(get(own, 'resolve'), undefined, [value]),
    (reason) => apply(get(own, 'reject'), undefined, [toEngine(reason)]),
  );
  return get(own, 'promise');
}

function fromError(error) {
  if (error instanceof DOMException) return make('DOMException', error.message, error.name);
  const { name, message } = error;
  const own = make(name in ERRORS ? name : 'Error', message);
  if (!(name in ERRORS)) set(own, 'name', name);
  if (Object.hasOwn(error, 'cause')) set(own, 'cause', toEngine(error.cause));
  if (typeof error.stack === 'string') set(own, 'stack', error.stack);
  for (const key of Object.keys(error)) set(own, key, toEngine(error[key]));
  return own;
}

function fromView(view) {
  const bytes = write_bytes(view);
  const name = view instanceof DataView ? 'DataView' : view[Symbol.toStringTag];
  return name === 'Uint8Array' ? bytes : make(name, get(bytes, 'buffer'));
}

function fromHeaderList(list) {
  const own = make('Headers');
  for (const [name, value] of list.toList()) invoke(own, 'append', name, value);
  return own;
}

/** The body of a request or response, which nothing can use again. */
function takeBody(body) {
  if (body === null) return null;
  if (isUnusable(body)) {
    throw new TypeError('Body has already been used. It can only be used once. Use tee() first if you need to read it twice.');
  }
  const { source, stream, length } = body;
  if (typeof source !== 'string' && !(source instanceof Uint8Array)) {
    const own = fromStream(stream);
    // Otherwise it has no `Content-Length`.
    return length === null ? own : invoke(own, 'pipeThrough', make('FixedLengthStream', length));
  }
  stream.getReader();
  return write_bytes(typeof source === 'string' ? new TextEncoder().encode(source) : source);
}

export function fromRequest(request, cf = request.cf) {
  const state = requestOf(request);
  const init = [
    'method', state.method, 'headers', fromHeaderList(state.headers), 'redirect', state.redirect,
    'signal', fromSignal(state.ownSignal),
  ];
  const body = takeBody(state.body);
  if (body !== null) init.push('body', body);
  if (cf !== undefined) init.push('cf', toEngine(cf));
  return make('Request', state.url.href, create_object(init));
}

export function fromResponse(response) {
  const state = responseOf(response);
  const { status, statusText } = state;
  const body = takeBody(state.body);
  const init = ['status', status, 'headers', fromHeaderList(state.headers)];
  // Otherwise it is the usual one for the status.
  if (statusText !== '') init.push('statusText', statusText);
  const { cf, encodeBody, webSocket } = state;
  for (const [name, value] of [['cf', cf], ['encodeBody', encodeBody], ['webSocket', webSocket]]) {
    if (value != null) init.push(name, toEngine(value));
  }
  return make('Response', body, create_object(init));
}

function fromSignal(signal) {
  const controller = make('AbortController');
  const abort = () => invoke(controller, 'abort', toEngine(signal.reason));
  if (signal.aborted) abort();
  else signal.addEventListener('abort', abort, { once: true });
  return get(controller, 'signal');
}

function fromStream(stream) {
  const known = handles.get(stream);
  const { isDisturbed, reader: lock } = readableOf(stream);
  if (known !== undefined && !isDisturbed && lock === undefined) {
    // Nothing has read from the engine's own, so it can go on without the program.
    stream.getReader();
    return known;
  }
  const reader = stream.getReader();
  const source = create_object([
    'pull', create_function((_, [controller]) => fromPromise(pull(reader, controller))),
    'cancel', create_function((_, [reason]) => fromPromise(reader.cancel(toProgram(reason)))),
  ]);
  return make('ReadableStream', source, create_object(['highWaterMark', 0]));
}

async function pull(reader, controller) {
  const { done, value } = await reader.read();
  if (done) invoke(controller, 'close');
  else invoke(controller, 'enqueue', toEngine(value));
}

function fromBlob(blob) {
  const { parts, type } = blobOf(blob);
  const own = parts.map((part) => (part instanceof BlobPart ? part.handle : write_bytes(part)));
  const options = ['type', type];
  if (!(blob instanceof File)) return make('Blob', create_array(own), create_object(options));
  options.push('lastModified', blob.lastModified);
  return make('File', create_array(own), blob.name, create_object(options));
}

function fromFormData(form) {
  const own = make('FormData');
  for (const [name, value] of form) invoke(own, 'append', name, toEngine(value));
  return own;
}
