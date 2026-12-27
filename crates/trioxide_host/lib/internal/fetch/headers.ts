// Headers (Fetch Standard §5.1).

import {
  defineIterable, failure, illegalInvocation, isObject, notConvertible, requireArguments,
  toByteString, toSequence,
} from 'internal/fetch/webidl';
import { INTERNAL, custom, defineClone, defineInterface } from 'internal/streams/common';
import {
  append_header, append_pairs, append_valid, clear_headers, combine_headers, create_headers, delete_header,
  find_header, get_header, has_header, has_line_end, header_iterators, header_pairs, is_token as isToken, list_cookies,
  list_headers, list_texts, normalize_header_value, set_header, set_valid,
} from 'native:http';

/** A header list, which is in Rust. Headers whose names only differ in case are combined. */
export class HeaderList {
  constructor(other = undefined) {
    return create_headers(HeaderList.prototype, other);
  }

  has(name) {
    return has_header(this, name);
  }

  get(name) {
    return get_header(this, name);
  }

  append(name, value) {
    append_header(this, name, value);
  }

  set(name, value) {
    set_header(this, name, value);
  }

  delete(name) {
    delete_header(this, name);
  }

  clear() {
    clear_headers(this);
  }

  get cookies() {
    return list_cookies(this);
  }

  /** The headers by the names that they were given. */
  toObject() {
    const headers = {};
    for (const [name, value] of combine_headers(this)) headers[name] = value;
    return headers;
  }

  /** The headers in the order they were given, with each cookie on its own. */
  toList() {
    return list_headers(this);
  }

  /** The same as one list of names and values. */
  toTexts() {
    return list_texts(this);
  }
}

/** What a `Headers` keeps for itself. */
export class HeadersState {
  constructor(list, guard) {
    this.list = list;
    this.guard = String(guard);
  }
}

let headersOf;

export class Headers {
  #own;

  static {
    headersOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) throw illegalInvocation();
      return value.#own;
    };
  }

  constructor(init = undefined, state = undefined) {
    if (init === INTERNAL) {
      this.#own = state;
      return;
    }
    const own: HeadersState = new HeadersState(new HeaderList(), 'none');
    this.#own = own;
    if (init !== undefined) fill(own, toHeadersInit(init, 'Headers contructor', 'init'));
  }

  append(name, value) {
    const headers: HeadersState = headersOf(this);
    if (headers.guard !== 'immutable' && append_valid(headers.list, name, value)) return;
    requireArguments(arguments.length, 2, 'Headers.append');
    append(headers, toByteString(name, 'Headers.append', 'name'), toByteString(value, 'Headers.append', 'value'));
  }

  delete(name) {
    const headers: HeadersState = headersOf(this);
    const own = checkedName(arguments.length, name, 'Headers.delete');
    checkGuard(headers);
    headers.list.delete(own);
  }

  get(name) {
    const headers: HeadersState = headersOf(this);
    const { list } = headers;
    const found = find_header(list, name);
    if (found !== undefined) return found;
    return list.get(checkedName(arguments.length, name, 'Headers.get'));
  }

  has(name) {
    const headers: HeadersState = headersOf(this);
    const { list } = headers;
    const found = find_header(list, name);
    if (found !== undefined) return found !== null;
    return list.has(checkedName(arguments.length, name, 'Headers.has'));
  }

  set(name, value) {
    const headers: HeadersState = headersOf(this);
    if (headers.guard !== 'immutable' && set_valid(headers.list, name, value)) return;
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
defineIterable(Headers, (value) => headersOf(value), (prototype) => {
  const iterate = header_iterators(prototype, 'Headers');
  return (value, part) => {
    const headers: HeadersState = headersOf(value);
    return iterate(headers.list, part);
  };
});
defineInterface(Headers, ['append', 'delete', 'get', 'has', 'set', 'getSetCookie']);
defineClone(Headers, null);

export { headersOf };

/** The public object of a header list. */
export function createHeaders(list, guard) {
  return new Headers(INTERNAL, new HeadersState(list, guard));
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

function checkGuard(headers: HeadersState) {
  if (headers.guard === 'immutable') throw new TypeError('immutable');
}

function append(headers: HeadersState, name, value) {
  const own = normalize_header_value(value);
  checkHeader(name, own, 'Headers.append');
  checkGuard(headers);
  headers.list.append(name, own);
}

/** Appends what `toHeadersInit` returned. */
export function fill(headers: HeadersState, init) {
  if (typeof init[0] === 'string') {
    checkGuard(headers);
    const invalid = append_pairs(headers.list, init);
    if (invalid !== -1) append(headers, init[invalid], init[invalid + 1]);
    return;
  }
  for (const header of init) {
    if (header.length !== 2) {
      const message = `expected name/value pair to be length 2, found ${header.length}.`;
      throw failure('Headers constructor', message);
    }
    append(headers, header[0], header[1]);
  }
}

const toPairs = toSequence(toSequence(toByteString));
/** The pairs of names and values, or all of those in one list. */
export function toHeadersInit(value, prefix, argument) {
  if (!isObject(value)) {
    throw notConvertible('Headers constructor', 'Argument 1', [
      'sequence<sequence<ByteString>>',
      'record<ByteString, ByteString>',
    ]);
  }
  const iterator = value[Symbol.iterator];
  if (iterator === Headers.prototype.entries && value instanceof Headers) return headersOf(value).list.toTexts();
  const pairs = header_pairs(value, iterator);
  if (pairs !== undefined) return pairs;
  if (typeof iterator === 'function') {
    return toPairs(value, prefix, argument, () => Reflect.apply(iterator, value, []));
  }
  return Reflect.ownKeys(value).map((key) => [
    toByteString(key, prefix, argument),
    toByteString(value[key], prefix, argument),
  ]);
}
