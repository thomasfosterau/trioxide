// The older API of `node:url`: `parse`, `resolve` and the objects they return.

import { checkString, codedError } from 'internal/errors';
import { provide } from 'internal/optional';
import { emitWarning } from 'internal/process/warning';
import { formatParts, SLASHED } from 'internal/url_format';
import { parse as parseUrl } from 'native:url';
import { parse as parseQuery } from 'querystring';

/** The schemes whose URLs have no host. */
const JAVASCRIPT = new Set(['javascript', 'javascript:']);
const HOST_LIMIT = 255;

const isIpv6 = (hostname) => hostname.startsWith('[') && hostname.endsWith(']');

function invalidUrl(input) {
  return Object.assign(codedError(TypeError, 'ERR_INVALID_URL', 'Invalid URL'), { input });
}

/** A URL without the white space around it, and with slashes for backslashes before its query. */
function normalize(url) {
  const text = url.replace(/^[\0- \u00a0\ufeff]+|[\0- \u00a0\ufeff]+$/g, '');
  const end = text.search(/[?#]/);
  if (end === -1) return text.replaceAll('\\', '/');
  return text.slice(0, end).replaceAll('\\', '/') + text.slice(end);
}

/** Where the host and the rest start after `//`: what is before the last `@` belongs to the user. */
function splitHost(rest) {
  const end = rest.search(/[#/?]/);
  const authority = (end === -1 ? rest : rest.slice(0, end)).replace(/[\t\n\r]/g, '');
  const at = authority.lastIndexOf('@');
  const start = at + 1;
  const length = authority.slice(start).search(/[ "%';<>\\^`{|}]/);
  const stop = length === -1 ? authority.length : start + length;
  return {
    auth: at === -1 ? undefined : authority.slice(0, at),
    host: authority.slice(start, stop),
    rest: authority.slice(stop) + (end === -1 ? '' : rest.slice(end)),
  };
}

let hasWarned = false;

/** Moves what can't be in a host to the path. */
function limitHostname(url, rest, input) {
  const { hostname } = url;
  const end = hostname.search(/[#/:?\\]/);
  if (end === -1) return rest;
  if (hostname[end] === ':' && !hasWarned) {
    hasWarned = true;
    // Not by its name, which would bring all of `node:process`.
    (globalThis.process.emitWarning ?? emitWarning)(
      `The URL ${input} is invalid. Future versions of Node.js will throw an error.`,
      'DeprecationWarning',
      'DEP0170',
    );
  }
  url.hostname = hostname.slice(0, end);
  return `/${hostname.slice(end)}${rest}`;
}

function toAscii(hostname) {
  return /^[\0-\x7f]*$/.test(hostname) ? hostname : (parseUrl(`ws://${hostname}`)?.[6] ?? '');
}

/** Reads the user, the host and the port, and returns what comes after them. */
function parseAuthority(url, text, input) {
  let { auth, host, rest } = splitHost(text);
  if (auth !== undefined) url.auth = decodeURIComponent(auth);
  url.host = host;
  url.parseHost();
  if (typeof url.hostname !== 'string') url.hostname = '';
  const hasIpv6 = isIpv6(url.hostname);
  if (!hasIpv6) rest = limitHostname(url, rest, input);
  url.hostname = url.hostname.length > HOST_LIMIT ? '' : url.hostname.toLowerCase();
  if (url.hostname !== '') {
    if (!hasIpv6) url.hostname = toAscii(url.hostname);
    // These would let one host look like another.
    const forbidden = hasIpv6 ? /[\0\t\n\r #%/<>?@\\^|]/ : /[\0\t\n\r #%/:<>?@[\\\]^|]/;
    if (url.hostname === '' || forbidden.test(url.hostname)) throw invalidUrl(input);
  }
  url.host = url.hostname + (url.port ? `:${url.port}` : '');
  if (hasIpv6) {
    url.hostname = url.hostname.slice(1, -1);
    if (!rest.startsWith('/')) rest = `/${rest}`;
  }
  return rest;
}

const escapeRest = (rest) => rest.replace(/[\t\n\r "'<>\\^`{|}]/g, (it) => {
  return `%${it.charCodeAt(0).toString(16).toUpperCase().padStart(2, '0')}`;
});

function Url() {
  this.protocol = null;
  this.slashes = null;
  this.auth = null;
  this.host = null;
  this.port = null;
  this.hostname = null;
  this.hash = null;
  this.search = null;
  this.query = null;
  this.pathname = null;
  this.path = null;
  this.href = null;
}

Url.prototype.parse = function parse(url, parseQueryString, slashesDenoteHost) {
  checkString(url, 'url');
  let rest = normalize(url);
  if (!slashesDenoteHost && !/[#]/.test(rest) && !/^[^?]*@/.test(rest)) {
    const simple = /^(\/\/?(?!\/)[^?\s]*)(\?[^\s]*)?$/.exec(rest);
    if (simple) {
      this.path = rest;
      this.href = rest;
      [, this.pathname] = simple;
      if (simple[2]) {
        [, , this.search] = simple;
        const query = this.search.slice(1);
        this.query = parseQueryString ? parseQuery(query) : query;
      } else if (parseQueryString) {
        this.query = { __proto__: null };
      }
      return this;
    }
  }

  const [proto] = /^[a-z0-9.+-]+:/i.exec(rest) ?? [];
  const lower = proto?.toLowerCase();
  if (proto) {
    this.protocol = lower;
    rest = rest.slice(proto.length);
  }
  let hasSlashes = false;
  if (slashesDenoteHost || proto || /^\/\/[^@/]+@[^@/]+/.test(rest)) {
    hasSlashes = rest.startsWith('//');
    if (hasSlashes && !JAVASCRIPT.has(lower)) {
      rest = rest.slice(2);
      this.slashes = true;
    }
  }
  if (!JAVASCRIPT.has(lower) && (hasSlashes || (proto && !SLASHED.has(proto)))) {
    rest = parseAuthority(this, rest, url);
  }
  if (!JAVASCRIPT.has(lower)) rest = escapeRest(rest);

  const [, pathname, search, hash] = /^([^?#]*)(\?[^#]*)?(#[^]*)?$/.exec(rest);
  if (hash !== undefined) this.hash = hash;
  if (search !== undefined) {
    this.search = search;
    this.query = parseQueryString ? parseQuery(search.slice(1)) : search.slice(1);
  } else if (parseQueryString) {
    this.query = { __proto__: null };
  }
  if (pathname) this.pathname = pathname;
  if (SLASHED.has(lower) && this.hostname && !this.pathname) this.pathname = '/';
  // For `http.request`
  if (this.pathname || this.search) this.path = (this.pathname || '') + (this.search || '');
  this.href = this.format();
  return this;
};

Url.prototype.parseHost = function parseHost() {
  let { host } = this;
  const [port] = /:[0-9]*$/.exec(host) ?? [];
  if (port) {
    if (port !== ':') this.port = port.slice(1);
    host = host.slice(0, -port.length);
  }
  if (host) this.hostname = host;
};

Url.prototype.format = function format() {
  return formatParts(this);
};

Url.prototype.resolve = function resolve(relative) {
  return this.resolveObject(parse(relative, false, true)).format();
};

/** Finishes a result whose parts are known. */
function finish(url) {
  url.href = url.format();
  return url;
}

function joinPath(url) {
  url.path = (url.pathname || '') + (url.search || '');
}

/** Moves the user out of a host such as `user@host`, which only URLs like those of `mailto:` have. */
function takeUser(url) {
  if (!url.host || url.host.indexOf('@') <= 0) return;
  [url.auth, url.host] = url.host.split('@');
  url.hostname = url.host;
}

/** A relative URL with a protocol that isn't the base's. */
function changeProtocol(result, relative) {
  if (!SLASHED.has(relative.protocol)) return finish(Object.assign(result, relative));
  result.protocol = relative.protocol;
  result.pathname = relative.pathname;
  if (!relative.host && relative.protocol !== 'file:') {
    // The first part of the path is the host.
    const parts = (relative.pathname || '').split('/');
    while (parts.length > 0 && !(relative.host = parts.shift()));
    relative.host ||= '';
    relative.hostname ||= '';
    if (parts[0] !== '') parts.unshift('');
    if (parts.length < 2) parts.unshift('');
    result.pathname = parts.join('/');
  }
  result.search = relative.search;
  result.query = relative.query;
  result.host = relative.host || '';
  result.auth = relative.auth;
  result.hostname = relative.hostname || relative.host;
  result.port = relative.port;
  if (result.pathname || result.search) joinPath(result);
  result.slashes ||= relative.slashes;
  return finish(result);
}

/** Resolves `.` and `..`, and returns how many `..` are left over. */
function removeDots(parts) {
  let up = 0;
  for (let index = parts.length - 1; index >= 0; index--) {
    const part = parts[index];
    if (part !== '.' && part !== '..' && up === 0) continue;
    parts.splice(index, 1);
    if (part === '..') up++;
    else if (part !== '.') up--;
  }
  return up;
}

const isAbsolute = (path) => Boolean(path) && path.startsWith('/');

Url.prototype.resolveObject = function resolveObject(relative) {
  if (typeof relative === 'string') relative = new Url().parse(relative, false, true);
  const result = Object.assign(new Url(), this);
  result.hash = relative.hash;
  if (relative.href === '') return finish(result);

  if (relative.slashes && !relative.protocol) {
    const { protocol, ...rest } = relative;
    Object.assign(result, rest);
    if (SLASHED.has(result.protocol) && result.hostname && !result.pathname) result.path = result.pathname = '/';
    return finish(result);
  }
  if (relative.protocol && relative.protocol !== result.protocol) return changeProtocol(result, relative);

  const isRelativeAbsolute = relative.host || isAbsolute(relative.pathname);
  let mustBeAbsolute = isRelativeAbsolute || isAbsolute(result.pathname) || (result.host && relative.pathname);
  const dropsDots = mustBeAbsolute;
  let parts = result.pathname ? result.pathname.split('/') : [];
  const relativeParts = relative.pathname ? relative.pathname.split('/') : [];
  // `..` can go up to the host of a URL without slashes, so it's a part of the path here.
  const hasHostInPath = result.protocol && !SLASHED.has(result.protocol);
  const addHost = (list, host) => {
    if (list[0] === '') list[0] = host;
    else list.unshift(host);
  };
  if (hasHostInPath) {
    result.hostname = '';
    result.port = null;
    if (result.host) addHost(parts, result.host);
    result.host = '';
    if (relative.protocol) {
      relative.hostname = null;
      relative.port = null;
      result.auth = null;
      if (relative.host) addHost(relativeParts, relative.host);
      relative.host = null;
    }
    mustBeAbsolute &&= relativeParts[0] === '' || parts[0] === '';
  }

  if (isRelativeAbsolute) {
    if (relative.host || relative.host === '') {
      if (result.host !== relative.host) result.auth = null;
      result.host = relative.host;
      result.port = relative.port;
    }
    if (relative.hostname || relative.hostname === '') {
      if (result.hostname !== relative.hostname) result.auth = null;
      result.hostname = relative.hostname;
    }
    result.search = relative.search;
    result.query = relative.query;
    parts = relativeParts;
  } else if (relativeParts.length > 0) {
    parts.pop();
    parts = parts.concat(relativeParts);
    result.search = relative.search;
    result.query = relative.query;
  } else if (relative.search !== null && relative.search !== undefined) {
    if (hasHostInPath) {
      result.hostname = result.host = parts.shift();
      takeUser(result);
    }
    result.search = relative.search;
    result.query = relative.query;
    if (result.pathname !== null || result.search !== null) joinPath(result);
    return finish(result);
  }
  if (parts.length === 0) {
    result.pathname = null;
    result.path = result.search ? `/${result.search}` : null;
    return finish(result);
  }

  const last = parts.at(-1);
  const endsInDots = last === '.' || last === '..';
  const endsInSlash = last === '' || (endsInDots && (result.host || relative.host || parts.length > 1));
  const up = removeDots(parts);
  if (!mustBeAbsolute && !dropsDots) for (let i = 0; i < up; i++) parts.unshift('..');
  if (mustBeAbsolute && parts[0] !== '' && !isAbsolute(parts[0])) parts.unshift('');
  if (endsInSlash && !parts.join('/').endsWith('/')) parts.push('');
  const isResultAbsolute = parts[0] === '' || isAbsolute(parts[0]);
  if (hasHostInPath) {
    result.hostname = result.host = isResultAbsolute ? '' : (parts.shift() ?? '');
    takeUser(result);
  }
  mustBeAbsolute ||= result.host && parts.length;
  if (mustBeAbsolute && !isResultAbsolute) parts.unshift('');
  if (parts.length === 0) {
    result.pathname = null;
    result.path = null;
  } else {
    result.pathname = parts.join('/');
  }
  if (result.pathname !== null || result.search !== null) joinPath(result);
  result.auth = relative.auth || result.auth;
  result.slashes ||= relative.slashes;
  return finish(result);
};

function parse(url, parseQueryString, slashesDenoteHost) {
  return url instanceof Url ? url : new Url().parse(url, parseQueryString, slashesDenoteHost);
}

const resolve = (from, to) => parse(from, false, true).resolve(to);
const resolveObject = (from, to) => (from ? parse(from, false, true).resolveObject(to) : to);

provide('url/legacy', { Url, parse, resolve, resolveObject });
