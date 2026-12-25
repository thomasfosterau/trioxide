// Headers (Fetch Standard §5.1).

import {
  defineIterable, failure, illegalInvocation, isObject, notConvertible, requireArguments,
  toByteString, toSequence,
} from 'internal/fetch/webidl';
import { INTERNAL, custom, defineClone, defineInterface } from 'internal/streams/common';
import { find_wide_unit, has_line_end, is_token as isToken, normalize_header_value } from 'native:http';

/** A header list. Headers whose names only differ in case are combined. */
export class HeaderList {
  /** By the name in lower case, the name as it was first given and the value. */
  #headers;
  /** The values of `Set-Cookie`, which can't be combined. */
  #cookies;
  #sorted;

  constructor(other = undefined) {
    this.#headers = new Map(other === undefined ? undefined : other.#headers);
    this.#cookies = other === undefined ? [] : [...other.#cookies];
  }

  has(name) {
    return this.#headers.has(name.toLowerCase());
  }

  get(name) {
    return this.#headers.get(name.toLowerCase())?.value ?? null;
  }

  append(name, value) {
    this.#sorted = undefined;
    const lower = name.toLowerCase();
    const existing = this.#headers.get(lower);
    if (existing === undefined) {
      this.#headers.set(lower, { name, value });
    } else {
      const separator = lower === 'cookie' ? '; ' : ', ';
      this.#headers.set(lower, { name: existing.name, value: `${existing.value}${separator}${value}` });
    }
    if (lower === 'set-cookie') this.#cookies.push(value);
  }

  set(name, value) {
    this.#sorted = undefined;
    const lower = name.toLowerCase();
    if (lower === 'set-cookie') this.#cookies = [value];
    this.#headers.set(lower, { name, value });
  }

  delete(name) {
    this.#sorted = undefined;
    const lower = name.toLowerCase();
    if (lower === 'set-cookie') this.#cookies = [];
    this.#headers.delete(lower);
  }

  clear() {
    this.#sorted = undefined;
    this.#headers.clear();
    this.#cookies = [];
  }

  get cookies() {
    return [...this.#cookies];
  }

  /** The headers by the names that they were given. */
  toObject() {
    const headers = {};
    for (const { name, value } of this.#headers.values()) headers[name] = value;
    return headers;
  }

  /** The headers in the order they were given, with each cookie on its own. */
  toList() {
    return this.#separate([...this.#headers].map(([lower, { name, value }]) => [lower, name, value]));
  }

  /** "Sort and combine". */
  sorted() {
    this.#sorted ??= this.#separate(
      [...this.#headers]
        .map(([lower, { value }]) => [lower, lower, value])
        .sort(([left], [right]) => (left < right ? -1 : 1)),
    );
    return this.#sorted;
  }

  #separate(headers) {
    return headers.flatMap(([lower, name, value]) => (
      lower === 'set-cookie' ? this.#cookies.map((cookie) => [name, cookie]) : [[name, value]]
    ));
  }
}

let headersOf;

export class Headers {
  /** `{ list, guard }` */
  #own;

  static {
    headersOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) throw illegalInvocation();
      return value.#own;
    };
  }

  constructor(init = undefined, own = undefined) {
    if (init === INTERNAL) {
      this.#own = own;
      return;
    }
    this.#own = { list: new HeaderList(), guard: 'none' };
    if (init !== undefined) fill(this.#own, toHeadersInit(init, 'Headers contructor', 'init'));
  }

  append(name, value) {
    const headers = headersOf(this);
    requireArguments(arguments.length, 2, 'Headers.append');
    append(headers, toByteString(name, 'Headers.append', 'name'), toByteString(value, 'Headers.append', 'value'));
  }

  delete(name) {
    const headers = headersOf(this);
    const own = checkedName(arguments.length, name, 'Headers.delete');
    checkGuard(headers);
    headers.list.delete(own);
  }

  get(name) {
    const { list } = headersOf(this);
    return list.get(checkedName(arguments.length, name, 'Headers.get'));
  }

  has(name) {
    const { list } = headersOf(this);
    return list.has(checkedName(arguments.length, name, 'Headers.has'));
  }

  set(name, value) {
    const headers = headersOf(this);
    requireArguments(arguments.length, 2, 'Headers.set');
    const ownName = toByteString(name, 'Headers.set', 'name');
    const ownValue = normalize_header_value(toByteString(value, 'Headers.set', 'value'));
    checkHeader(ownName, ownValue, 'Headers.set');
    checkGuard(headers);
    headers.list.set(ownName, ownValue);
  }

  getSetCookie() {
    return headersOf(this).list.cookies;
  }

  [custom](depth, options, inspect) {
    return `Headers ${inspect(headersOf(this).list.toObject(), { ...options, depth: options.depth ?? depth })}`;
  }
}
defineIterable(Headers, (value) => headersOf(value).list.sorted());
defineInterface(Headers, ['append', 'delete', 'get', 'has', 'set', 'getSetCookie']);
defineClone(Headers, null);

export { headersOf };

/** The public object of a header list. */
export function createHeaders(list, guard) {
  return new Headers(INTERNAL, { list, guard });
}

function checkedName(length, value, prefix) {
  requireArguments(length, 1, prefix);
  const name = toByteString(value, prefix, 'name');
  if (!isToken(name)) throw failure(prefix, `"${name}" is an invalid header name.`);
  return name;
}

/** Checks what `normalize_header_value` returned. */
function checkHeader(name, value, prefix) {
  if (!isToken(name)) throw failure(prefix, `"${name}" is an invalid header name.`);
  if (has_line_end(value)) throw failure(prefix, `"${value}" is an invalid header value.`);
}

function checkGuard({ guard }) {
  if (guard === 'immutable') throw new TypeError('immutable');
}

function append(headers, name, value) {
  const own = normalize_header_value(value);
  checkHeader(name, own, 'Headers.append');
  checkGuard(headers);
  headers.list.append(name, own);
}

/** Appends what `toHeadersInit` returned. */
export function fill(headers, init) {
  for (const header of init) {
    if (header.length !== 2) {
      const message = `expected name/value pair to be length 2, found ${header.length}.`;
      throw failure('Headers constructor', message);
    }
    append(headers, header[0], header[1]);
  }
}

const toPairs = toSequence(toSequence(toByteString));
const toPair = toSequence(toByteString);

const isByteString = (value) => typeof value === 'string' && find_wide_unit(value) === -1;

/** `toPairs` of an array, which is likely to have what it should. */
function fromArray(list, prefix, argument) {
  const pairs = [];
  for (const pair of list) {
    if (Array.isArray(pair) && pair.length === 2 && isByteString(pair[0]) && isByteString(pair[1])) {
      pairs.push([pair[0], pair[1]]);
    } else {
      pairs.push(toPair(pair, prefix, `${argument}[${pairs.length}]`));
    }
  }
  return pairs;
}

/** The pairs of names and values. */
export function toHeadersInit(value, prefix, argument) {
  if (!isObject(value)) {
    throw notConvertible('Headers constructor', 'Argument 1', [
      'sequence<sequence<ByteString>>',
      'record<ByteString, ByteString>',
    ]);
  }
  const iterator = value[Symbol.iterator];
  if (iterator === Headers.prototype.entries && value instanceof Headers) return headersOf(value).list.toList();
  if (typeof iterator === 'function') {
    if (Array.isArray(value)) return fromArray(value, prefix, argument);
    return toPairs(value, prefix, argument, () => Reflect.apply(iterator, value, []));
  }
  return Reflect.ownKeys(value).map((key) => [
    toByteString(key, prefix, argument),
    toByteString(value[key], prefix, argument),
  ]);
}
