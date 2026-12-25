// V8's format for values, which `node:v8` reads and writes: a tag for each value, then its parts. Others
// store it, so it has to be exactly the same.

import { Buffer } from 'buffer';
import { codedError } from 'internal/errors';
import { types } from 'util';

const VERSION = 15;

const VIEWS = {
  Int8Array: 'b',
  Uint8Array: 'B',
  Uint8ClampedArray: 'C',
  Int16Array: 'w',
  Uint16Array: 'W',
  Int32Array: 'd',
  Uint32Array: 'D',
  Float16Array: 'h',
  Float32Array: 'f',
  Float64Array: 'F',
  BigInt64Array: 'q',
  BigUint64Array: 'Q',
};
const ERRORS = {
  EvalError: 'E', RangeError: 'R', ReferenceError: 'F', SyntaxError: 'S', TypeError: 'T', URIError: 'U',
};

const invalidType = (message) => codedError(TypeError, 'ERR_INVALID_ARG_TYPE', message);

const typeName = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag).get;
const viewName = (view) => Reflect.apply(typeName, view, []);

const isInt32 = (value) => (value | 0) === value && !Object.is(value, -0);
const isOneByte = (text) => !/[^\0-\xff]/.test(text);

/** How V8 names what it can't write */
function describe(value) {
  if (typeof value === 'symbol') return String(value);
  if (typeof value === 'function') return Function.prototype.toString.call(value);
  const name = value.constructor?.name;
  return `#<${typeof name === 'string' && name !== '' ? name : 'Object'}>`;
}

export class Serializer {
  #bytes = new Uint8Array(64);
  #view = new DataView(this.#bytes.buffer);
  #size = 0;
  #ids = new Map();
  #transferred = new Map();
  #hasHostViews = false;

  #reserve(count) {
    const needed = this.#size + count;
    if (needed <= this.#bytes.length) return;
    const bytes = new Uint8Array(Math.max(needed, this.#bytes.length * 2));
    bytes.set(this.#bytes);
    this.#bytes = bytes;
    this.#view = new DataView(bytes.buffer);
  }

  #byte(byte) {
    this.#reserve(1);
    this.#bytes[this.#size++] = byte;
  }

  #tag(tag) {
    this.#byte(tag.charCodeAt(0));
  }

  #varint(value) {
    let rest = value;
    while (rest >= 0x80) {
      this.#byte((rest % 0x80) | 0x80);
      rest = Math.floor(rest / 0x80);
    }
    this.#byte(rest);
  }

  #raw(bytes) {
    this.#reserve(bytes.length);
    this.#bytes.set(bytes, this.#size);
    this.#size += bytes.length;
  }

  #double(value) {
    this.#reserve(8);
    this.#view.setFloat64(this.#size, value, true);
    this.#size += 8;
  }

  writeHeader() {
    this.#byte(0xff);
    this.#varint(VERSION);
  }

  writeValue(value) {
    this.#value(value);
    return true;
  }

  releaseBuffer() {
    const buffer = Buffer.from(this.#bytes.slice(0, this.#size).buffer);
    this.#bytes = new Uint8Array(64);
    this.#view = new DataView(this.#bytes.buffer);
    this.#size = 0;
    return buffer;
  }

  transferArrayBuffer(id, buffer) {
    if (!types.isAnyArrayBuffer(buffer)) throw invalidType('arrayBuffer must be an ArrayBuffer or SharedArrayBuffer');
    this.#transferred.set(buffer, id >>> 0);
  }

  writeUint32(value) {
    this.#varint(value >>> 0);
  }

  writeUint64(high, low) {
    let rest = (BigInt(high >>> 0) << 32n) | BigInt(low >>> 0);
    while (rest >= 0x80n) {
      this.#byte(Number(rest & 0x7fn) | 0x80);
      rest >>= 7n;
    }
    this.#byte(Number(rest));
  }

  writeDouble(value) {
    this.#double(Number(value));
  }

  writeRawBytes(source) {
    if (!ArrayBuffer.isView(source)) throw invalidType('source must be a TypedArray or a DataView');
    this.#raw(new Uint8Array(source.buffer, source.byteOffset, source.byteLength));
  }

  _setTreatArrayBufferViewsAsHostObjects(hasHostViews) {
    this.#hasHostViews = Boolean(hasHostViews);
  }

  #fail(value) {
    const DataCloneError = this._getDataCloneError;
    throw new DataCloneError(`${typeof value === 'string' ? value : describe(value)} could not be cloned.`);
  }

  #value(value) {
    switch (typeof value) {
      case 'undefined':
        return this.#tag('_');
      case 'boolean':
        return this.#tag(value ? 'T' : 'F');
      case 'number':
        return this.#number(value);
      case 'bigint':
        this.#tag('Z');
        return this.#bigint(value);
      case 'string':
        return this.#string(value);
      case 'object':
        return value === null ? this.#tag('0') : this.#object(value);
      default:
        return this.#fail(value);
    }
  }

  #number(value) {
    if (isInt32(value)) {
      this.#tag('I');
      this.#varint(((value << 1) ^ (value >> 31)) >>> 0);
    } else {
      this.#tag('N');
      this.#double(value);
    }
  }

  #bigint(value) {
    const isNegative = value < 0n;
    let rest = isNegative ? -value : value;
    const digits = [];
    for (; rest > 0n; rest >>= 64n) digits.push(BigInt.asUintN(64, rest));
    this.#varint(digits.length * 16 + Number(isNegative));
    this.#reserve(digits.length * 8);
    for (const digit of digits) {
      this.#view.setBigUint64(this.#size, digit, true);
      this.#size += 8;
    }
  }

  #string(text) {
    if (isOneByte(text)) {
      this.#tag('"');
      this.#varint(text.length);
      this.#reserve(text.length);
      for (let index = 0; index < text.length; index++) this.#bytes[this.#size++] = text.charCodeAt(index);
      return;
    }
    const length = text.length * 2;
    // The text starts at an even place, so that it can be used where it is.
    const width = length < 0x80 ? 1 : Math.ceil((32 - Math.clz32(length)) / 7);
    if ((this.#size + 1 + width) % 2 === 1) this.#byte(0);
    this.#tag('c');
    this.#varint(length);
    this.#reserve(length);
    for (let index = 0; index < text.length; index++) {
      this.#view.setUint16(this.#size, text.charCodeAt(index), true);
      this.#size += 2;
    }
  }

  #object(value) {
    const isView = ArrayBuffer.isView(value);
    if (isView && !this.#hasHostViews && !this.#ids.has(value)) this.#object(value.buffer);
    const known = this.#ids.get(value);
    if (known !== undefined) {
      this.#tag('^');
      this.#varint(known);
      return;
    }
    this.#ids.set(value, this.#ids.size);
    if (types.isProxy(value)) {
      this.#fail('#<Object>');
    } else if (Array.isArray(value)) {
      this.#array(value);
    } else if (isView) {
      this.#arrayBufferView(value);
    } else if (types.isAnyArrayBuffer(value)) {
      this.#arrayBuffer(value);
    } else if (types.isDate(value)) {
      this.#tag('D');
      this.#double(Date.prototype.getTime.call(value));
    } else if (types.isBoxedPrimitive(value)) {
      this.#wrapper(value);
    } else if (types.isRegExp(value)) {
      this.#tag('R');
      this.#string(value.source);
      let flags = 0;
      for (const flag of value.flags) flags |= 1 << 'gimyus-dv'.indexOf(flag);
      this.#varint(flags);
    } else if (types.isMap(value)) {
      this.#tag(';');
      const entries = [...Map.prototype.entries.call(value)];
      for (const [key, item] of entries) {
        this.#value(key);
        this.#value(item);
      }
      this.#tag(':');
      this.#varint(entries.length * 2);
    } else if (types.isSet(value)) {
      this.#tag("'");
      const items = [...Set.prototype.values.call(value)];
      for (const item of items) this.#value(item);
      this.#tag(',');
      this.#varint(items.length);
    } else if (types.isNativeError(value)) {
      this.#error(value);
    } else if (this.#isPlain(value)) {
      this.#tag('o');
      const count = this.#properties(value, Object.keys(value));
      this.#tag('{');
      this.#varint(count);
    } else {
      this.#fail(value);
    }
  }

  #isPlain(value) {
    return !(
      types.isPromise(value) || types.isWeakMap(value) || types.isWeakSet(value) || value instanceof WeakRef ||
      types.isGeneratorObject(value) || types.isMapIterator(value) || types.isSetIterator(value) ||
      types.isArgumentsObject(value) || value === globalThis || (typeof Intl === 'object' && isOfIntl(value))
    );
  }

  #wrapper(value) {
    const own = value.valueOf();
    if (types.isBooleanObject(value)) {
      this.#tag(Boolean.prototype.valueOf.call(value) ? 'y' : 'x');
    } else if (types.isNumberObject(value)) {
      this.#tag('n');
      this.#double(Number.prototype.valueOf.call(value));
    } else if (types.isBigIntObject(value)) {
      this.#tag('z');
      this.#bigint(BigInt.prototype.valueOf.call(value));
    } else if (types.isStringObject(value)) {
      this.#tag('s');
      this.#string(String.prototype.valueOf.call(value));
    } else {
      this.#fail(typeof own === 'symbol' ? '#<Symbol>' : value);
    }
  }

  /** Writes the properties that are still there when it's their turn, and returns how many */
  #properties(object, keys) {
    let count = 0;
    for (const key of keys) {
      if (!Object.hasOwn(object, key)) continue;
      const index = Number(key);
      const isIndex = index >= 0 && index < 0xffffffff && String(index) === key && Number.isInteger(index);
      this.#value(isIndex ? index : key);
      this.#value(object[key]);
      count++;
    }
    return count;
  }

  #array(array) {
    const { length } = array;
    let isDense = true;
    let isDouble = false;
    for (let index = 0; index < length && isDense; index++) isDense = Object.hasOwn(array, index);
    if (!isDense) {
      this.#tag('a');
      this.#varint(length);
      const count = this.#properties(array, Object.keys(array));
      this.#tag('@');
      this.#varint(count);
      this.#varint(length);
      return;
    }
    this.#tag('A');
    this.#varint(length);
    const keys = Object.keys(array).slice(length);
    // V8 keeps numbers as doubles if one of them has to be one, and writes them so.
    isDouble = array.every((item) => typeof item === 'number') && !array.every(isInt32);
    for (let index = 0; index < length; index++) {
      if (index >= array.length || !Object.hasOwn(array, index)) {
        this.#tag('-');
      } else if (isDouble) {
        this.#tag('N');
        this.#double(array[index]);
      } else {
        this.#value(array[index]);
      }
    }
    const count = this.#properties(array, keys);
    this.#tag('$');
    this.#varint(count);
    this.#varint(length);
  }

  #arrayBuffer(buffer) {
    const id = this.#transferred.get(buffer);
    if (types.isSharedArrayBuffer(buffer)) {
      if (typeof this._getSharedArrayBufferId !== 'function') this.#fail('#<SharedArrayBuffer>');
      this.#tag('u');
      this.#varint(this._getSharedArrayBufferId(buffer) >>> 0);
      return;
    }
    if (id !== undefined) {
      this.#tag('t');
      this.#varint(id);
      return;
    }
    if (buffer.detached) {
      const DataCloneError = this._getDataCloneError;
      throw new DataCloneError('An ArrayBuffer is detached and could not be cloned.');
    }
    this.#tag(buffer.resizable ? '~' : 'B');
    this.#varint(buffer.byteLength);
    if (buffer.resizable) this.#varint(buffer.maxByteLength);
    this.#raw(new Uint8Array(buffer));
  }

  #arrayBufferView(view) {
    if (this.#hasHostViews) {
      this.#tag('\\');
      if (typeof this._writeHostObject !== 'function') this.#fail(view);
      this._writeHostObject(view);
      return;
    }
    this.#tag('V');
    this.#tag(types.isDataView(view) ? '?' : VIEWS[viewName(view)]);
    this.#varint(view.byteOffset);
    this.#varint(view.byteLength);
    this.#varint(0);
  }

  #error(error) {
    this.#tag('r');
    const kind = ERRORS[String(error.name)];
    if (kind) this.#tag(kind);
    const own = (name) => Object.getOwnPropertyDescriptor(error, name);
    const message = own('message');
    if (message) {
      this.#tag('m');
      this.#string(String(message.value));
    }
    const { stack } = error;
    if (typeof stack === 'string') {
      this.#tag('s');
      this.#string(stack);
    }
    if (own('cause')) {
      this.#tag('c');
      this.#value(error.cause);
    }
    this.#tag('.');
  }
}

/** Whether an object is of a class of `Intl`, which none can be written of */
function isOfIntl(value) {
  const tag = value[Symbol.toStringTag];
  return typeof tag === 'string' && tag.startsWith('Intl.') && value instanceof Intl[tag.slice(5)];
}

Serializer.prototype._getDataCloneError = Error;

const damaged = () => new Error('Unable to deserialize cloned data.');

export class Deserializer {
  #bytes;
  #view;
  #position = 0;
  #version = 0;
  #objects = [];
  #transferred = new Map();

  constructor(buffer) {
    if (!ArrayBuffer.isView(buffer)) throw invalidType('buffer must be a TypedArray or a DataView');
    this.buffer = buffer;
    this.#bytes = new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength);
    this.#view = new DataView(buffer.buffer, buffer.byteOffset, buffer.byteLength);
  }

  #byte() {
    if (this.#position >= this.#bytes.length) throw damaged();
    return this.#bytes[this.#position++];
  }

  #tag() {
    let byte;
    do byte = this.#byte();
    while (byte === 0);
    return String.fromCharCode(byte);
  }

  /** What comes next, which may be nothing */
  #peek() {
    let position = this.#position;
    while (this.#bytes[position] === 0) position++;
    return position < this.#bytes.length ? String.fromCharCode(this.#bytes[position]) : undefined;
  }

  #varint() {
    let value = 0;
    let scale = 1;
    for (;;) {
      const byte = this.#byte();
      if (scale < 2 ** 32) value += (byte & 0x7f) * scale;
      scale *= 0x80;
      if (byte < 0x80) return value % 2 ** 32;
    }
  }

  #take(length) {
    if (length > this.#bytes.length - this.#position) throw damaged();
    this.#position += length;
    return this.#position - length;
  }

  #double() {
    return this.#view.getFloat64(this.#take(8), true);
  }

  /** Runs what reads something outside of a value, which has an error of its own */
  #read(name, read) {
    try {
      return read();
    } catch {
      throw new Error(`${name}() failed`);
    }
  }

  readHeader() {
    if (this.#bytes[this.#position] === 0xff) {
      this.#position++;
      this.#version = this.#varint();
    }
    if (this.#version === 0 || this.#version > VERSION) {
      throw new Error('Unable to deserialize cloned data due to invalid or unsupported version.');
    }
    return true;
  }

  readValue() {
    return this.#value();
  }

  getWireFormatVersion() {
    return this.#version;
  }

  transferArrayBuffer(id, buffer) {
    if (!types.isAnyArrayBuffer(buffer)) throw invalidType('arrayBuffer must be an ArrayBuffer or SharedArrayBuffer');
    this.#transferred.set(id >>> 0, buffer);
  }

  readUint32() {
    return this.#read('ReadUint32', () => this.#varint());
  }

  readUint64() {
    return this.#read('ReadUint64', () => {
      let value = 0n;
      for (let shift = 0n; ; shift += 7n) {
        const byte = this.#byte();
        value |= BigInt(byte & 0x7f) << shift;
        if (byte < 0x80) return [Number((value >> 32n) & 0xffffffffn), Number(value & 0xffffffffn)];
      }
    });
  }

  readDouble() {
    return this.#read('ReadDouble', () => this.#double());
  }

  _readRawBytes(length) {
    return this.#read('ReadRawBytes', () => this.#take(length));
  }

  readRawBytes(length) {
    const offset = this._readRawBytes(length);
    return Buffer.from(this.buffer.buffer, this.buffer.byteOffset + offset, length);
  }

  #add(id, object) {
    this.#objects[id] = object;
    return object;
  }

  #value() {
    const value = this.#plainValue();
    if (types.isAnyArrayBuffer(value) && this.#peek() === 'V') {
      this.#tag();
      return this.#arrayBufferView(value);
    }
    return value;
  }

  #plainValue() {
    const tag = this.#tag();
    switch (tag) {
      case '?':
        this.#varint();
        return this.#value();
      case '_':
        return undefined;
      case '0':
        return null;
      case 'T':
        return true;
      case 'F':
        return false;
      case 'I': {
        const value = this.#varint();
        return (value >>> 1) ^ -(value & 1);
      }
      case 'U':
        return this.#varint();
      case 'N':
        return this.#double();
      case 'Z':
        return this.#bigint();
      case 'S':
      case '"':
      case 'c':
        return this.#string(tag);
      case '^': {
        const id = this.#varint();
        if (!(id in this.#objects)) throw damaged();
        return this.#objects[id];
      }
      default:
        return this.#object(tag);
    }
  }

  #string(tag = this.#tag()) {
    if (tag !== 'S' && tag !== '"' && tag !== 'c') throw damaged();
    const length = this.#varint();
    if (tag === 'c' && length % 2 === 1) throw damaged();
    const start = this.#take(length);
    const bytes = Buffer.from(this.#bytes.buffer, this.#bytes.byteOffset + start, length);
    return bytes.toString({ S: 'utf8', '"': 'latin1', c: 'utf16le' }[tag]);
  }

  #bigint() {
    const field = this.#varint();
    const start = this.#take(field >>> 1);
    let value = 0n;
    for (let index = (field >>> 1) - 1; index >= 0; index--) value = (value << 8n) | BigInt(this.#bytes[start + index]);
    return field & 1 ? -value : value;
  }

  #object(tag) {
    const id = this.#objects.length;
    this.#objects.length++;
    switch (tag) {
      case 'o': {
        const object = this.#add(id, {});
        if (this.#properties(object, '{') !== this.#varint()) throw damaged();
        return object;
      }
      case 'a': {
        const length = this.#varint();
        const array = this.#add(id, new Array(length));
        if (this.#properties(array, '@') !== this.#varint() || this.#varint() !== length) throw damaged();
        return array;
      }
      case 'A': {
        const length = this.#varint();
        if (length > this.#bytes.length - this.#position) throw damaged();
        const array = this.#add(id, new Array(length));
        for (let index = 0; index < length; index++) {
          if (this.#peek() === '-') this.#tag();
          else array[index] = this.#value();
        }
        if (this.#properties(array, '$') !== this.#varint() || this.#varint() !== length) throw damaged();
        return array;
      }
      case 'D':
        return this.#add(id, new Date(this.#double()));
      case 'y':
        return this.#add(id, Object(true));
      case 'x':
        return this.#add(id, Object(false));
      case 'n':
        return this.#add(id, Object(this.#double()));
      case 'z':
        return this.#add(id, Object(this.#bigint()));
      case 's':
        return this.#add(id, Object(this.#string()));
      case 'R':
        return this.#add(id, this.#regexp());
      case ';': {
        const map = this.#add(id, new Map());
        let count = 0;
        for (; this.#peek() !== ':'; count += 2) {
          const key = this.#value();
          map.set(key, this.#value());
        }
        this.#tag();
        if (this.#varint() !== count) throw damaged();
        return map;
      }
      case "'": {
        const set = this.#add(id, new Set());
        let count = 0;
        for (; this.#peek() !== ','; count++) set.add(this.#value());
        this.#tag();
        if (this.#varint() !== count) throw damaged();
        return set;
      }
      case 'B':
      case '~': {
        const length = this.#varint();
        const most = tag === '~' ? this.#varint() : length;
        if (most < length) throw damaged();
        const start = this.#take(length);
        const buffer = new ArrayBuffer(length, tag === '~' ? { maxByteLength: most } : undefined);
        new Uint8Array(buffer).set(this.#bytes.subarray(start, start + length));
        return this.#add(id, buffer);
      }
      case 't': {
        const buffer = this.#transferred.get(this.#varint());
        if (!buffer) throw damaged();
        return this.#add(id, buffer);
      }
      case 'u': {
        const shared = this.#varint();
        const own = this.#transferred.get(shared);
        const buffer = this._getSharedArrayBufferFromId?.(shared) ?? own;
        if (!buffer) throw damaged();
        return this.#add(id, buffer);
      }
      case 'r':
        return this.#add(id, this.#error(id));
      case '\\':
        if (typeof this._readHostObject !== 'function') throw damaged();
        return this.#add(id, this._readHostObject());
      default:
        throw damaged();
    }
  }

  #properties(object, end) {
    for (let count = 0; ; count++) {
      if (this.#peek() === end) {
        this.#tag();
        return count;
      }
      const key = this.#value();
      if (typeof key !== 'string' && typeof key !== 'number') throw damaged();
      const value = this.#value();
      Object.defineProperty(object, key, { value, configurable: true, enumerable: true, writable: true });
    }
  }

  #regexp() {
    const source = this.#string();
    const bits = this.#varint();
    let flags = '';
    for (const [index, flag] of [...'gimyus-dv'].entries()) if (bits & (1 << index)) flags += flag;
    try {
      return new RegExp(source, flags);
    } catch {
      throw damaged();
    }
  }

  #arrayBufferView(buffer) {
    const kind = this.#tag();
    const offset = this.#varint();
    const length = this.#varint();
    if (this.#version >= 14) this.#varint();
    if (offset + length > buffer.byteLength) throw damaged();
    const id = this.#objects.length;
    if (kind === '?') return this.#add(id, new DataView(buffer, offset, length));
    const name = Object.keys(VIEWS).find((own) => VIEWS[own] === kind);
    const View = globalThis[name];
    if (!View || offset % View.BYTES_PER_ELEMENT || length % View.BYTES_PER_ELEMENT) throw damaged();
    return this.#add(id, new View(buffer, offset, length / View.BYTES_PER_ELEMENT));
  }

  #error(id) {
    const error = this.#add(id, new Error());
    let stack;
    for (;;) {
      const tag = this.#tag();
      const kind = Object.keys(ERRORS).find((own) => ERRORS[own] === tag);
      if (kind) {
        Object.setPrototypeOf(error, globalThis[kind].prototype);
      } else if (tag === 'm') {
        define(error, 'message', this.#string());
      } else if (tag === 'c') {
        define(error, 'cause', this.#value());
      } else if (tag === 's') {
        stack = this.#string();
      } else if (tag === '.') {
        define(error, 'stack', stack);
        return error;
      } else {
        throw damaged();
      }
    }
  }
}

function define(error, name, value) {
  Object.defineProperty(error, name, { value, configurable: true, writable: true });
}
