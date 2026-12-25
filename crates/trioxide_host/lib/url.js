// node:url, and the globals URL and URLSearchParams.

import { checkString, codedError, invalidArgumentType } from 'internal/errors';
import { pathOf } from 'internal/file_url';
import { provided, required } from 'internal/optional';
import { format } from 'internal/url_format';
import { define_global } from 'native:global';
import { inspect as show, set_clone_steps } from 'native:util';
import { parse, parse_query, serialize_query, update } from 'native:url';

const custom = Symbol.for('nodejs.util.inspect.custom');

function missing(...names) {
  const list = names.map((name) => `"${name}"`).join(' and ');
  const noun = names.length === 1 ? 'argument' : 'arguments';
  return codedError(TypeError, 'ERR_MISSING_ARGS', `The ${list} ${noun} must be specified`);
}

function pairsFrom(init) {
  if (init == null) return [];
  if (typeof init !== 'object' && typeof init !== 'function') {
    const text = `${init}`;
    return parse_query(text.startsWith('?') ? text.slice(1) : text);
  }
  const list = [];
  if (init[Symbol.iterator] != null) {
    for (const pair of init) {
      const own = pair == null ? [] : [...pair];
      if (own.length !== 2) {
        throw codedError(
          TypeError,
          'ERR_INVALID_TUPLE',
          'Each query pair must be an iterable [name, value] tuple',
        );
      }
      list.push(`${own[0]}`.toWellFormed(), `${own[1]}`.toWellFormed());
    }
    return list;
  }
  for (const name of Reflect.ownKeys(init)) {
    if (Object.prototype.propertyIsEnumerable.call(init, name)) {
      list.push(`${name}`.toWellFormed(), `${init[name]}`.toWellFormed());
    }
  }
  return list;
}

const IteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));

function iterate(params, pick) {
  let index = 0;
  return {
    __proto__: IteratorPrototype,
    next() {
      const list = params.list;
      if (index >= list.length) return { value: undefined, done: true };
      index += 2;
      return { value: pick(list[index - 2], list[index - 1]), done: false };
    },
  };
}

let listOf;
let attach;

export class URLSearchParams {
  // Names and values in turn, in an object that iterators can share.
  #state = { list: [] };
  #url = null;

  static {
    listOf = (params) => params.#state;
    attach = (params, url) => (params.#url = url);
  }

  constructor(init = undefined) {
    this.#state.list = init instanceof URLSearchParams ? [...init.#state.list] : pairsFrom(init);
  }

  #changed() {
    if (this.#url !== null) this.#url.search = this.toString();
  }

  get size() {
    return this.#state.list.length / 2;
  }

  append(name, value) {
    if (arguments.length < 2) throw missing('name', 'value');
    this.#state.list.push(`${name}`.toWellFormed(), `${value}`.toWellFormed());
    this.#changed();
  }

  delete(name, value = undefined) {
    if (arguments.length < 1) throw missing('name');
    name = `${name}`.toWellFormed();
    if (value !== undefined) value = `${value}`;
    const list = this.#state.list;
    for (let i = 0; i < list.length; ) {
      if (list[i] === name && (value === undefined || list[i + 1] === value)) list.splice(i, 2);
      else i += 2;
    }
    this.#changed();
  }

  get(name) {
    if (arguments.length < 1) throw missing('name');
    name = `${name}`.toWellFormed();
    const list = this.#state.list;
    for (let i = 0; i < list.length; i += 2) if (list[i] === name) return list[i + 1];
    return null;
  }

  getAll(name) {
    if (arguments.length < 1) throw missing('name');
    name = `${name}`.toWellFormed();
    const list = this.#state.list;
    return list.filter((_, i) => i % 2 === 1 && list[i - 1] === name);
  }

  has(name, value = undefined) {
    if (arguments.length < 1) throw missing('name');
    name = `${name}`.toWellFormed();
    if (value !== undefined) value = `${value}`;
    const list = this.#state.list;
    for (let i = 0; i < list.length; i += 2) {
      if (list[i] === name && (value === undefined || list[i + 1] === value)) return true;
    }
    return false;
  }

  set(name, value) {
    if (arguments.length < 2) throw missing('name', 'value');
    name = `${name}`.toWellFormed();
    value = `${value}`.toWellFormed();
    const list = this.#state.list;
    let isFound = false;
    for (let i = 0; i < list.length; ) {
      if (list[i] !== name) i += 2;
      else if (isFound) list.splice(i, 2);
      else {
        list[i + 1] = value;
        isFound = true;
        i += 2;
      }
    }
    if (!isFound) list.push(name, value);
    this.#changed();
  }

  sort() {
    const list = this.#state.list;
    const pairs = [];
    for (let i = 0; i < list.length; i += 2) pairs.push([list[i], list[i + 1]]);
    pairs.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
    this.#state.list = pairs.flat();
    this.#changed();
  }

  forEach(callback, thisArg = undefined) {
    if (typeof callback !== 'function') {
      throw invalidArgumentType('callback', 'of type function', callback);
    }
    for (const [name, value] of this) callback.call(thisArg, value, name, this);
  }

  entries() {
    return iterate(this.#state, (name, value) => [name, value]);
  }

  keys() {
    return iterate(this.#state, (name) => name);
  }

  values() {
    return iterate(this.#state, (_, value) => value);
  }

  toString() {
    return serialize_query(this.#state.list);
  }

  [custom](depth) {
    if (typeof depth === 'number' && depth < 0) return '[Object]';
    const pairs = [...this].map(([name, value]) => `${show(name)} => ${show(value)}`);
    const text = pairs.join(', ');
    if (pairs.length === 0) return 'URLSearchParams {}';
    if (text.length <= 72) return `URLSearchParams { ${text} }`;
    return `URLSearchParams {\n  ${pairs.join(',\n  ')} }`;
  }
}
Object.defineProperties(URLSearchParams.prototype, {
  [Symbol.iterator]: {
    value: URLSearchParams.prototype.entries,
    configurable: true,
    writable: true,
  },
  [Symbol.toStringTag]: { value: 'URLSearchParams', configurable: true },
});

export class URL {
  // href, origin, protocol, username, password, host, hostname, port, pathname, search, hash
  #parts;
  #params = null;

  constructor(url, base = undefined) {
    if (arguments.length === 0) throw missing('url');
    const input = `${url}`;
    if (base !== undefined) base = `${base}`;
    this.#parts = parse(input, base);
    if (this.#parts === undefined) {
      const error = codedError(TypeError, 'ERR_INVALID_URL', 'Invalid URL');
      error.input = input;
      if (base !== undefined) error.base = base;
      throw error;
    }
  }

  static canParse(url, base = undefined) {
    return parse(`${url}`, base === undefined ? undefined : `${base}`) !== undefined;
  }

  static parse(url, base = undefined) {
    return URL.canParse(url, base) ? new URL(url, base) : null;
  }

  static createObjectURL(obj) {
    return required('objectUrls', 'URL.createObjectURL').create(obj);
  }

  static revokeObjectURL(url) {
    if (arguments.length === 0) throw missing('url');
    required('objectUrls', 'URL.revokeObjectURL').revoke(url);
  }

  #update(part, value) {
    this.#parts = update(this.#parts[0], part, `${value}`);
  }

  get href() {
    return this.#parts[0];
  }
  set href(value) {
    const parts = parse(`${value}`);
    if (parts === undefined) throw codedError(TypeError, 'ERR_INVALID_URL', 'Invalid URL');
    this.#parts = parts;
    this.#reload();
  }
  get origin() {
    return this.#parts[1];
  }
  get protocol() {
    return this.#parts[2];
  }
  set protocol(value) {
    this.#update('protocol', value);
  }
  get username() {
    return this.#parts[3];
  }
  set username(value) {
    this.#update('username', value);
  }
  get password() {
    return this.#parts[4];
  }
  set password(value) {
    this.#update('password', value);
  }
  get host() {
    return this.#parts[5];
  }
  set host(value) {
    this.#update('host', value);
  }
  get hostname() {
    return this.#parts[6];
  }
  set hostname(value) {
    this.#update('hostname', value);
  }
  get port() {
    return this.#parts[7];
  }
  set port(value) {
    this.#update('port', value);
  }
  get pathname() {
    return this.#parts[8];
  }
  set pathname(value) {
    this.#update('pathname', value);
  }
  get search() {
    return this.#parts[9];
  }
  set search(value) {
    this.#update('search', value);
    this.#reload();
  }
  get searchParams() {
    if (this.#params === null) {
      this.#params = new URLSearchParams(this.#parts[9]);
      attach(this.#params, this);
    }
    return this.#params;
  }
  get hash() {
    return this.#parts[10];
  }
  set hash(value) {
    this.#update('hash', value);
  }

  /** Gives `searchParams` what the query has now. */
  #reload() {
    if (this.#params !== null) listOf(this.#params).list = parse_query(this.#parts[9].slice(1));
  }

  toString() {
    return this.#parts[0];
  }

  toJSON() {
    return this.#parts[0];
  }

  [custom](depth, options, inspect) {
    if (typeof depth === 'number' && depth < 0) return '[Object]';
    const shown = {};
    for (const name of [
      'href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port',
      'pathname', 'search', 'searchParams', 'hash',
    ]) {
      shown[name] = this[name];
    }
    return `URL ${inspect(shown, options)}`;
  }
}
for (const name of ['canParse', 'parse', 'createObjectURL', 'revokeObjectURL']) Object.defineProperty(URL, name, { enumerable: true });
Object.defineProperty(URL.prototype, Symbol.toStringTag, { value: 'URL', configurable: true });
for (const name of ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port',
  'pathname', 'search', 'searchParams', 'hash', 'toString', 'toJSON']) {
  Object.defineProperty(URL.prototype, name, { enumerable: true });
}
for (const name of ['append', 'delete', 'get', 'getAll', 'has', 'set', 'sort', 'forEach', 'entries',
  'keys', 'values', 'size', 'toString']) {
  Object.defineProperty(URLSearchParams.prototype, name, { enumerable: true });
}

export function fileURLToPath(value) {
  const url = typeof value === 'string' ? new URL(value) : value;
  return pathOf(url);
}

export function fileURLToPathBuffer(value) {
  const url = typeof value === 'string' ? new URL(value) : value;
  return required('url/bytes', '`fileURLToPathBuffer`')(url);
}

export function pathToFileURL(path) {
  checkString(path, 'path');
  const absolute = path.startsWith('/') ? path : `${process.cwd()}/${path}`;
  const url = new URL('file:///');
  url.pathname = absolute.replace(/[%\\\n\r\t?#]/g, (it) => encodeURIComponent(it));
  return url;
}

for (const [name, value] of Object.entries({ URL, URLSearchParams })) {
  define_global(name, value);
  set_clone_steps(value.prototype, null);
}

/** The options that `http.request` takes for a URL. */
export function urlToHttpOptions(url) {
  const { hostname, pathname, port, username, password, search } = url;
  const options = {
    __proto__: null,
    ...url,
    protocol: url.protocol,
    hostname: hostname?.startsWith('[') ? hostname.slice(1, -1) : hostname,
    hash: url.hash,
    search,
    pathname,
    path: `${pathname || ''}${search || ''}`,
    href: url.href,
  };
  if (port !== '') options.port = Number(port);
  if (username || password) {
    options.auth = `${decodeURIComponent(username)}:${decodeURIComponent(password)}`;
  }
  return options;
}

export const domainToASCII = (domain) => required('url/domains', '`domainToASCII`').domainToASCII(`${domain}`);
export const domainToUnicode = (domain) => required('url/domains', '`domainToUnicode`').domainToUnicode(`${domain}`);

// These are only there if the program takes them from this module (`OPTIONAL_EXPORTS`).
export const { Url, parse: legacyParse, resolve, resolveObject } = provided('url/legacy') ?? {};

export { format, legacyParse as parse };
export default {
  URL,
  URLSearchParams,
  Url,
  domainToASCII,
  domainToUnicode,
  fileURLToPath,
  fileURLToPathBuffer,
  format,
  parse: legacyParse,
  pathToFileURL,
  resolve,
  resolveObject,
  urlToHttpOptions,
};
