// node:buffer, and the global Buffer.

import {
  checkInteger,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import { required } from 'internal/optional';
import {
  alloc as allocate,
  byte_length,
  compare as compareBytes,
  concat as concatBytes,
  copy as copyBytes,
  encoding as encodingOf,
  fill as fillBytes,
  from_bytes,
  from_string,
  index_of,
  set_prototype,
  to_string,
  write as writeText,
} from 'native:buffer';
import { define_global } from 'native:global';

const customInspect = Symbol.for('nodejs.util.inspect.custom');
const MAX_LENGTH = 2 ** 53 - 1;
export const kMaxLength = MAX_LENGTH;
export const kStringMaxLength = 536870888;
export const constants = { MAX_LENGTH, MAX_STRING_LENGTH: kStringMaxLength };
export let INSPECT_MAX_BYTES = 50;

const { atob, btoa } = globalThis;

/** What buffers are made with. It shares its prototype with the public constructor. */
class FastBuffer extends Uint8Array {}

const isView = (value) => value instanceof Uint8Array;

function checkedEncoding(encoding) {
  if (encoding === undefined || encoding === '') return 'utf8';
  const name = encodingOf(encoding);
  if (name === undefined) {
    throw codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
  }
  return name;
}

function checkSize(size) {
  if (typeof size !== 'number') throw invalidArgumentType('size', 'of type number', size);
  if (!(size >= 0 && size <= MAX_LENGTH)) {
    throw outOfRange('size', `>= 0 && <= ${MAX_LENGTH}`, size);
  }
}

export function Buffer(value, encodingOrOffset, length) {
  if (typeof value === 'number') {
    if (typeof encodingOrOffset === 'string') {
      throw invalidArgumentType('string', 'of type string', value);
    }
    return Buffer.alloc(value);
  }
  return Buffer.from(value, encodingOrOffset, length);
}
Object.setPrototypeOf(Buffer, Uint8Array);
Buffer.prototype = FastBuffer.prototype;
Object.defineProperty(Buffer.prototype, 'constructor', {
  value: Buffer,
  configurable: true,
  writable: true,
});
Object.defineProperty(Buffer, Symbol.species, { configurable: true, get: () => FastBuffer });
set_prototype(Buffer.prototype);

const EXPECTED =
  'of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object';

function fromObject(value) {
  if (value.length !== undefined || value.buffer instanceof ArrayBuffer) {
    if (typeof value.length !== 'number') return allocate(0);
    if (isView(value)) return from_bytes(value);
    const buffer = allocate(value.length);
    for (let i = 0; i < buffer.length; i++) buffer[i] = value[i];
    return buffer;
  }
  if (value.type === 'Buffer' && Array.isArray(value.data)) return fromObject(value.data);
  return undefined;
}

Buffer.from = function from(value, encodingOrOffset, length) {
  if (typeof value === 'string') return from_string(value, checkedEncoding(encodingOrOffset));
  if (typeof value === 'object' && value !== null) {
    if (value instanceof ArrayBuffer) {
      const offset = encodingOrOffset === undefined ? 0 : +encodingOrOffset || 0;
      const most = value.byteLength - offset;
      if (most < 0) {
        throw codedError(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS', '"offset" is outside of buffer bounds');
      }
      if (length !== undefined && length > most) {
        throw codedError(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS', '"length" is outside of buffer bounds');
      }
      return new FastBuffer(value, offset, length === undefined ? most : Math.max(length, 0));
    }
    const primitive = value.valueOf?.();
    if (primitive != null && primitive !== value && typeof primitive !== 'number') {
      return Buffer.from(primitive, encodingOrOffset, length);
    }
    const buffer = fromObject(value);
    if (buffer !== undefined) return buffer;
    if (typeof value[Symbol.toPrimitive] === 'function') {
      const text = value[Symbol.toPrimitive]('string');
      if (typeof text === 'string') return from_string(text, checkedEncoding(encodingOrOffset));
    }
  }
  throw invalidArgumentType('first argument', EXPECTED, value);
};

Buffer.of = function of(...items) {
  return fromObject(items);
};

Buffer.alloc = function alloc(size, fill, encoding) {
  checkSize(size);
  const buffer = allocate(size);
  return fill !== undefined && fill !== 0 && size > 0 ? buffer.fill(fill, encoding) : buffer;
};

Buffer.allocUnsafe = function allocUnsafe(size) {
  checkSize(size);
  return allocate(size);
};
Buffer.allocUnsafeSlow = function allocUnsafeSlow(size) {
  checkSize(size);
  return allocate(size);
};

Buffer.isBuffer = function isBuffer(value) {
  return value instanceof Buffer;
};

Buffer.isEncoding = function isEncoding(encoding) {
  return typeof encoding === 'string' && encoding !== '' && encodingOf(encoding) !== undefined;
};

Buffer.byteLength = function byteLength(value, encoding) {
  if (typeof value === 'string') return byte_length(value, encodingOf(encoding) ?? 'utf8');
  if (ArrayBuffer.isView(value) || value instanceof ArrayBuffer) return value.byteLength;
  throw invalidArgumentType(
    'string',
    'of type string or an instance of Buffer or ArrayBuffer',
    value,
  );
};

Buffer.concat = function concat(list, length) {
  if (!Array.isArray(list)) throw invalidArgumentType('list', 'an instance of Array', list);
  list.forEach((part, i) => {
    if (!isView(part)) {
      throw invalidArgumentType(`list[${i}]`, 'an instance of Buffer or Uint8Array', part);
    }
  });
  if (length !== undefined) checkInteger(length, 'length', 0, MAX_LENGTH);
  return concatBytes(list, length);
};

Buffer.compare = function compare(a, b) {
  for (const [name, value] of [['buf1', a], ['buf2', b]]) {
    if (!isView(value)) throw invalidArgumentType(name, 'an instance of Buffer or Uint8Array', value);
  }
  return compareBytes(a, b);
};

Buffer.copyBytesFrom = function copyBytesFrom(view, offset = 0, length = view.length - offset) {
  return from_bytes(view.subarray(offset, offset + length));
};
Buffer.poolSize = 8192;

/** An offset as `subarray` takes it. */
function clamp(value, length, otherwise) {
  if (value === undefined) return otherwise;
  const offset = Math.trunc(+value) || 0;
  return offset < 0 ? Math.max(offset + length, 0) : Math.min(offset, length);
}

function find(buffer, value, offset, encoding, isLast) {
  let from = offset;
  let own = encoding;
  if (typeof from === 'string') {
    own = from;
    from = undefined;
  }
  from = +from;
  if (Number.isNaN(from)) from = isLast ? buffer.length : 0;
  from = Math.trunc(from);
  if (from < 0) from += buffer.length;
  if (from < 0) {
    if (isLast) return -1;
    from = 0;
  }
  let searched;
  if (typeof value === 'number') searched = allocate(1).fill(value & 255);
  else if (typeof value === 'string') searched = from_string(value, checkedEncoding(own));
  else if (isView(value)) searched = value;
  else {
    throw invalidArgumentType(
      'value',
      'one of type number or string or an instance of Buffer or Uint8Array',
      value,
    );
  }
  if (searched.length === 0) return Math.min(from, buffer.length);
  return index_of(buffer, searched, from, isLast);
}

function defineMethods(methods) {
  for (const name of Object.keys(methods)) {
    Object.defineProperty(Buffer.prototype, name, {
      value: methods[name],
      configurable: true,
      enumerable: true,
      writable: true,
    });
  }
}

defineMethods({
  toString(encoding, start, end) {
    if (arguments.length === 0) return to_string(this, 'utf8');
    const { length } = this;
    let from = start > 0 ? Math.trunc(start) || 0 : 0;
    if (from >= length) from = length;
    const to = end === undefined || end > length ? length : Math.trunc(end) || 0;
    if (to <= from) return '';
    return to_string(this, checkedEncoding(encoding), from, to);
  },
  toJSON() {
    return { type: 'Buffer', data: [...this] };
  },
  equals(other) {
    if (!isView(other)) {
      throw invalidArgumentType('otherBuffer', 'an instance of Buffer or Uint8Array', other);
    }
    return this === other || (this.length === other.length && compareBytes(this, other) === 0);
  },
  compare(target, targetStart = 0, targetEnd = target.length, start = 0, end = this.length) {
    if (!isView(target)) {
      throw invalidArgumentType('target', 'an instance of Buffer or Uint8Array', target);
    }
    checkInteger(targetStart, 'targetStart', 0, MAX_LENGTH);
    checkInteger(targetEnd, 'targetEnd', 0, target.length);
    checkInteger(start, 'sourceStart', 0, MAX_LENGTH);
    checkInteger(end, 'sourceEnd', 0, this.length);
    return compareBytes(this.subarray(start, end), target.subarray(targetStart, targetEnd));
  },
  copy(target, targetStart = 0, start = 0, end = this.length) {
    if (!isView(target)) {
      throw invalidArgumentType('target', 'an instance of Buffer or Uint8Array', target);
    }
    if (targetStart < 0) throw outOfRange('targetStart', '>= 0', targetStart);
    if (start < 0 || start > this.length) {
      throw outOfRange('sourceStart', `>= 0 && <= ${this.length}`, start);
    }
    if (end < 0) throw outOfRange('sourceEnd', '>= 0', end);
    if (end <= start) return 0;
    return copyBytes(this, target, targetStart, start, end);
  },
  slice(start, end) {
    return this.subarray(start, end);
  },
  subarray(start, end) {
    const from = clamp(start, this.length, 0);
    const to = clamp(end, this.length, this.length);
    return new FastBuffer(this.buffer, this.byteOffset + from, Math.max(to - from, 0));
  },
  write(text, offset, length, encoding) {
    if (typeof text !== 'string') throw invalidArgumentType('argument', 'of type string', text);
    let [from, most, own] = [offset, length, encoding];
    if (typeof from === 'string') [from, own] = [undefined, from];
    else if (typeof most === 'string') [most, own] = [undefined, most];
    if (from !== undefined) checkInteger(from, 'offset', 0, this.length);
    else from = 0;
    if (most !== undefined) checkInteger(most, 'length', 0, this.length);
    return writeText(this, text, from, most, checkedEncoding(own));
  },
  fill(value, offset, end, encoding) {
    let [from, to, own] = [offset, end, encoding];
    if (typeof from === 'string') [from, to, own] = [undefined, undefined, from];
    else if (typeof to === 'string') [to, own] = [undefined, to];
    from ??= 0;
    checkInteger(from, 'offset', 0, MAX_LENGTH);
    if (to === undefined) to = this.length;
    else checkInteger(to, 'end', 0, this.length);
    if (from >= to) return this;
    let pattern = value;
    if (typeof value === 'string') {
      pattern = value === '' ? new Uint8Array(1) : from_string(value, checkedEncoding(own));
    } else if (typeof value === 'number' || typeof value === 'boolean') {
      pattern = new Uint8Array([value]);
    }
    if (!isView(pattern)) pattern = new Uint8Array([Number(value)]);
    if (pattern.length === 0) throw invalidArgumentValue('value', value);
    fillBytes(this, pattern, from, to);
    return this;
  },
  indexOf(value, offset, encoding) {
    return find(this, value, offset, encoding, false);
  },
  lastIndexOf(value, offset, encoding) {
    return find(this, value, offset, encoding, true);
  },
  includes(value, offset, encoding) {
    return this.indexOf(value, offset, encoding) !== -1;
  },
  swap16() {
    return swap(this, 2);
  },
  swap32() {
    return swap(this, 4);
  },
  swap64() {
    return swap(this, 8);
  },
});
for (const encoding of ['ascii', 'base64', 'base64url', 'latin1', 'hex', 'ucs2', 'utf8']) {
  const name = encodingOf(encoding);
  defineMethods({
    [`${encoding}Slice`](start, end) {
      const { length } = this;
      const [from, to] = [indexIn(start, 0), indexIn(end, length)];
      const last = Math.max(from, to);
      if (last > length) throw codedError(RangeError, 'ERR_OUT_OF_RANGE', 'Index out of range');
      return to_string(this, name, from, last);
    },
    [`${encoding}Write`](text, offset, length) {
      if (typeof text !== 'string') throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'argument must be a string');
      const from = offset === undefined ? 0 : Math.trunc(offset) || 0;
      if (from < 0 || from > this.length) {
        throw codedError(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS', '"offset" is outside of buffer bounds');
      }
      const most = this.length - from;
      return writeText(this, text, from, Math.min(length === undefined ? most : indexIn(length, 0), most), name);
    },
  });
}

/** What Node's own methods take as an index, which isn't checked any further */
function indexIn(value, otherwise) {
  if (value === undefined) return otherwise;
  const index = Math.trunc(value) || 0;
  if (index < 0) throw codedError(RangeError, 'ERR_OUT_OF_RANGE', 'Index out of range');
  return index;
}

const { toString: toLocaleString } = Buffer.prototype;
defineMethods({ toLocaleString });

function inspect() {
  const shown = to_string(this, 'hex', 0, INSPECT_MAX_BYTES).replace(/(.{2})(?!$)/g, '$1 ');
  const rest = this.length - INSPECT_MAX_BYTES;
  const more = rest > 0 ? ` ... ${rest} more byte${rest > 1 ? 's' : ''}` : '';
  return `<${this.constructor.name} ${shown}${more}>`;
}
Object.defineProperty(Buffer.prototype, customInspect, { value: inspect, configurable: true, writable: true });
defineMethods({ inspect });
for (const name of ['parent', 'offset']) {
  const get = name === 'parent' ? 'buffer' : 'byteOffset';
  Object.defineProperty(Buffer.prototype, name, {
    configurable: true,
    enumerable: true,
    get() {
      return this instanceof Buffer ? this[get] : undefined;
    },
  });
}

function swap(buffer, size) {
  if (buffer.length % size !== 0) {
    throw codedError(
      RangeError,
      'ERR_INVALID_BUFFER_SIZE',
      `Buffer size must be a multiple of ${size * 8}-bits`,
    );
  }
  for (let i = 0; i < buffer.length; i += size) buffer.subarray(i, i + size).reverse();
  return buffer;
}

function checkRoom(buffer, offset, size) {
  if (typeof offset !== 'number') throw invalidArgumentType('offset', 'of type number', offset);
  const most = buffer.length - size;
  if (Number.isInteger(offset) && offset >= 0 && offset <= most) return;
  if (!Number.isInteger(offset)) throw outOfRange('offset', 'an integer', offset);
  if (most < 0) {
    throw codedError(
      RangeError,
      'ERR_BUFFER_OUT_OF_BOUNDS',
      'Attempt to access memory outside buffer bounds',
    );
  }
  throw outOfRange('offset', `>= 0 and <= ${most}`, offset);
}

function checkValue(value, least, most, size) {
  if (value >= least && value <= most) return;
  const n = typeof least === 'bigint' ? 'n' : '';
  let range = `>= ${least}${n} and <= ${most}${n}`;
  if (size > 4) {
    range =
      least == 0
        ? `>= 0${n} and < 2${n} ** ${size * 8}${n}`
        : `>= -(2${n} ** ${size * 8 - 1}${n}) and < 2${n} ** ${size * 8 - 1}${n}`;
  }
  throw outOfRange('value', range, value);
}

const view = (buffer) => new DataView(buffer.buffer, buffer.byteOffset, buffer.length);

// The accessors for each type: `readUInt16LE` and so on.
for (const [name, type, size, least, most] of [
  ['UInt8', 'Uint8', 1, 0, 0xff],
  ['Int8', 'Int8', 1, -0x80, 0x7f],
  ['UInt16', 'Uint16', 2, 0, 0xffff],
  ['Int16', 'Int16', 2, -0x8000, 0x7fff],
  ['UInt32', 'Uint32', 4, 0, 0xffffffff],
  ['Int32', 'Int32', 4, -0x80000000, 0x7fffffff],
  ['BigUInt64', 'BigUint64', 8, 0n, 2n ** 64n - 1n],
  ['BigInt64', 'BigInt64', 8, -(2n ** 63n), 2n ** 63n - 1n],
  ['Float', 'Float32', 4],
  ['Double', 'Float64', 8],
]) {
  for (const order of size === 1 ? [''] : ['LE', 'BE']) {
    const get = `get${type}`;
    const set = `set${type}`;
    const read = {
      [`read${name}${order}`](offset = 0) {
        checkRoom(this, offset, size);
        return view(this)[get](offset, order === 'LE');
      },
      [`write${name}${order}`](value, offset = 0) {
        const own = typeof least === 'bigint' ? value : +value;
        if (least !== undefined) checkValue(own, least, most, size);
        checkRoom(this, offset, size);
        view(this)[set](offset, own, order === 'LE');
        return offset + size;
      },
    };
    defineMethods(read);
    if (name.includes('UInt')) {
      const alias = (it) => it.replace('UInt', 'Uint');
      for (const key of Object.keys(read)) defineMethods({ [alias(key)]: read[key] });
    }
  }
}

// Integers of up to six bytes.
for (const isSigned of [false, true]) {
  for (const order of ['LE', 'BE']) {
    const name = `${isSigned ? 'Int' : 'UInt'}${order}`;
    const digits = (length) =>
      Array.from({ length }, (_, i) => (order === 'LE' ? length - 1 - i : i));
    const checkLength = (length) => checkInteger(length, 'byteLength', 1, 6);
    const own = {
      [`read${name}`](offset, length) {
        if (offset === undefined) throw invalidArgumentType('offset', 'of type number', offset);
        checkLength(length);
        checkRoom(this, offset, length);
        const value = digits(length).reduce((sum, i) => sum * 256 + this[offset + i], 0);
        const limit = 2 ** (length * 8);
        return isSigned && value >= limit / 2 ? value - limit : value;
      },
      [`write${name}`](value, offset, length) {
        checkLength(length);
        const limit = 2 ** (length * 8);
        checkValue(+value, isSigned ? -limit / 2 : 0, isSigned ? limit / 2 - 1 : limit - 1, length);
        checkRoom(this, offset, length);
        let rest = +value < 0 ? +value + limit : +value;
        for (const i of digits(length).reverse()) {
          this[offset + i] = rest % 256;
          rest = Math.floor(rest / 256);
        }
        return offset + length;
      },
    };
    defineMethods(own);
    if (!isSigned) {
      for (const key of Object.keys(own)) defineMethods({ [key.replace('UInt', 'Uint')]: own[key] });
    }
  }
}

export function isUtf8(input) {
  try {
    new TextDecoder('utf-8', { fatal: true }).decode(input);
    return true;
  } catch {
    return false;
  }
}

export function isAscii(input) {
  return new Uint8Array(input.buffer ?? input).every((byte) => byte < 128);
}

export function transcode(source, from, to) {
  return from_string(to_string(source, checkedEncoding(from)), checkedEncoding(to));
}

export function SlowBuffer(size) {
  return Buffer.allocUnsafeSlow(size);
}

define_global('Buffer', Buffer);

export function resolveObjectURL(url) {
  return required('objectUrls', 'resolveObjectURL').resolve(url);
}

// `internal/blob` runs before this module if the program takes these from it.
const { Blob, File } = globalThis;

export { Blob, File, atob, btoa };
export default {
  Blob,
  Buffer,
  File,
  INSPECT_MAX_BYTES,
  SlowBuffer,
  atob,
  btoa,
  constants,
  isAscii,
  isUtf8,
  kMaxLength,
  kStringMaxLength,
  resolveObjectURL,
  transcode,
};
