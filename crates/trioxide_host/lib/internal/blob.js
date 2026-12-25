// Blob and File. `node:buffer` has them too, if a program asks it for them, so programs that only
// use Buffer don't get streams with it.

import { codedError, invalidArgumentType } from 'internal/errors';
import { custom, defineClone, defineGlobals, defineInterface, invalidThis, invalidValue } from 'internal/streams/common';
import { ReadableStream } from 'internal/streams/readable';

const NOT_IN_TYPES = /[^\u{0020}-\u{007E}]/u;

let blobOf;
let cloneBlob;
let createBlob;

export class Blob {
  /**
   * `{ parts, size, type }`: the bytes are in parts, as they were given. Those that are still in a file
   * aren't arrays, but have `length`, `subarray` and `bytes`, which reads them.
   */
  #own;

  static {
    blobOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
    // A copy of a file is only a blob, as in Node.
    cloneBlob = (value) => {
      const own = blobOf(value);
      if (own === undefined) return {};
      checkCloneable(own);
      return Blob.#of(own.parts, own.type);
    };
    createBlob = Blob.#of;
  }

  constructor(sources = [], options = undefined) {
    if (sources === null || typeof sources === 'string' || typeof sources[Symbol.iterator] !== 'function') {
      throw invalidArgumentType('sources', 'a sequence', sources);
    }
    if (options != null && typeof options !== 'object' && typeof options !== 'function') {
      throw invalidArgumentType('options', 'a dictionary', options);
    }
    const { type = '', endings = 'transparent' } = options ?? {};
    const lineEndings = `${endings}`;
    if (lineEndings !== 'transparent' && lineEndings !== 'native') {
      throw invalidValue(TypeError, 'property', 'options.endings', lineEndings);
    }
    const parts = [];
    for (const source of sources) addPart(parts, source, lineEndings === 'native');
    this.#own = { parts, size: sizeOf(parts), type: checkedType(type) };
  }

  /** A blob that shares its bytes with another. */
  static #of(parts, type) {
    const blob = new Blob();
    blob.#own = { parts, size: sizeOf(parts), type };
    return blob;
  }

  get type() {
    return check(this).type;
  }

  get size() {
    return check(this).size;
  }

  slice(start = 0, end = undefined, contentType = '') {
    const { parts, size } = check(this);
    const within = (value) => {
      const own = toInteger(value);
      return own < 0 ? Math.max(size + own, 0) : Math.min(own, size);
    };
    const first = within(start);
    const last = end === undefined ? size : within(end);
    const type = checkedType(contentType);
    const taken = [];
    let at = 0;
    for (const part of parts) {
      const from = Math.max(first - at, 0);
      const to = Math.min(last - at, part.length);
      if (from < to) taken.push(part.subarray(from, to));
      at += part.length;
    }
    return Blob.#of(taken, type);
  }

  arrayBuffer() {
    const blob = blobOf(this);
    if (blob === undefined) return Promise.reject(invalidThis('Blob'));
    return readAll(blob);
  }

  text() {
    const blob = blobOf(this);
    if (blob === undefined) return Promise.reject(invalidThis('Blob'));
    return readAll(blob).then((buffer) => new TextDecoder().decode(buffer));
  }

  bytes() {
    const blob = blobOf(this);
    if (blob === undefined) return Promise.reject(invalidThis('Blob'));
    return readAll(blob).then((buffer) => new Uint8Array(buffer));
  }

  stream() {
    const { parts } = check(this);
    const steps = stepsOf(parts);
    let pending;
    return new ReadableStream({
      type: 'bytes',
      pull(controller) {
        const { promise, resolve, reject } = Promise.withResolvers();
        pending = { resolve, reject };
        const readNext = () => {
          if (pending === undefined) return;
          if (steps.length === 0) {
            controller.close();
            controller.byobRequest?.respond(0);
            pending.resolve();
            pending = undefined;
            return;
          }
          const part = steps.shift();
          if (part !== undefined) {
            let bytes;
            try {
              bytes = bytesOf(part);
            } catch (error) {
              pending.reject(error);
              pending = undefined;
              return;
            }
            controller.enqueue(bytes === part ? part.slice() : bytes);
          }
          queueMicrotask(() => {
            if (controller.desiredSize >= 0) {
              readNext();
              return;
            }
            pending?.resolve();
            pending = undefined;
          });
        };
        readNext();
        return promise;
      },
      cancel(reason) {
        pending?.reject(reason);
        pending = undefined;
      },
    }, { highWaterMark: 0 });
  }

  [custom](depth, options, inspect) {
    if (depth < 0) return '[Blob]';
    const { size, type } = check(this);
    return show('Blob', { size, type }, options, inspect);
  }
}
defineInterface(Blob, ['size', 'type', 'slice', 'stream', 'text', 'arrayBuffer', 'bytes']);
defineClone(Blob, {
  name: 'Blob',
  clone: cloneBlob,
  // Other blobs may have the same parts.
  send(blob) {
    const { parts, type } = blobOf(blob);
    checkCloneable(blobOf(blob));
    return [parts.map((part) => part.slice()), type];
  },
  receive: ([parts, type]) => createBlob(parts, type),
});

export class File extends Blob {
  #name;
  #lastModified;

  constructor(fileBits, fileName, options = {}) {
    if (arguments.length < 2) {
      throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "fileBits" and "fileName" arguments must be specified');
    }
    super(fileBits, options);
    const { lastModified } = options ?? {};
    this.#lastModified = lastModified === undefined ? Date.now() : +lastModified || 0;
    this.#name = `${fileName}`.toWellFormed();
  }

  get name() {
    return this.#name;
  }

  get lastModified() {
    return this.#lastModified;
  }

  [custom](depth, options, inspect) {
    if (depth < 0) return '[File]';
    const { size, type, name, lastModified } = this;
    return show('File', { size, type, name, lastModified }, options, inspect);
  }
}
defineInterface(File, ['name', 'lastModified']);
defineGlobals({ Blob, File });

export { blobOf, createBlob };

/** A blob with the bytes of another, or nothing for any other value. */
export const copyBlob = (value) => (blobOf(value) === undefined ? undefined : cloneBlob(value));

const bytesOf = (part) => (part instanceof Uint8Array ? part : part.bytes());

function checkCloneable({ parts }) {
  if (parts.some((part) => !(part instanceof Uint8Array))) {
    throw codedError(TypeError, 'ERR_INVALID_STATE', 'Invalid state: File-backed Blobs are not cloneable');
  }
}

function check(value) {
  const blob = blobOf(value);
  if (blob === undefined) throw invalidThis('Blob');
  return blob;
}

function show(name, properties, options, inspect) {
  const depth = options.depth == null ? null : options.depth - 1;
  return `${name} ${inspect(properties, { ...options, depth })}`;
}

function addPart(parts, source, usesNativeEndings) {
  const blob = blobOf(source);
  if (blob !== undefined) {
    parts.push(...blob.parts);
    return;
  }
  let bytes;
  if (source instanceof ArrayBuffer || source instanceof SharedArrayBuffer) {
    bytes = new Uint8Array(source).slice();
  } else if (ArrayBuffer.isView(source)) {
    bytes = new Uint8Array(source.buffer, source.byteOffset, source.byteLength).slice();
  } else {
    let text = `${source}`;
    if (usesNativeEndings) text = text.replace(/\r\n/g, '\n');
    bytes = new TextEncoder().encode(text);
  }
  if (bytes.length > 0) parts.push(bytes);
}

function sizeOf(parts) {
  let size = 0;
  for (const part of parts) size += part.length;
  return size;
}

function checkedType(type) {
  const text = `${type}`;
  return NOT_IN_TYPES.test(text) ? '' : text.toLowerCase();
}

/** Web IDL's conversion to `long long`. */
function toInteger(value) {
  const number = Math.trunc(Number(value));
  return Number.isFinite(number) ? number : 0;
}

/** What Node reads of a blob in one job each: the parts, and nothing between two of them. */
function stepsOf(parts) {
  return parts.flatMap((part, index) => (index === 0 ? [part] : [undefined, part]));
}

function readAll({ parts, size }) {
  const { promise, resolve, reject } = Promise.withResolvers();
  const steps = stepsOf(parts);
  const bytes = new Uint8Array(size);
  let at = 0;
  const readNext = () => {
    if (steps.length === 0) {
      resolve(bytes.buffer);
      return;
    }
    const part = steps.shift();
    if (part !== undefined) {
      try {
        bytes.set(bytesOf(part), at);
      } catch (error) {
        reject(error);
        return;
      }
      at += part.length;
    }
    queueMicrotask(readNext);
  };
  readNext();
  return promise;
}
