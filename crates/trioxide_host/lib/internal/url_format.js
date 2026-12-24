// `format` of node:url.

import { checkObject, codedError, invalidArgumentType } from 'internal/errors';

const SLASHED = new Set(['http:', 'https:', 'ftp:', 'gopher:', 'file:', 'ws:', 'wss:']);

function unsupported(what) {
  return codedError(Error, 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', `url.format() of ${what} isn't supported in compiled programs`);
}

function primitive(value) {
  if (typeof value === 'string') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? `${value}` : '';
  return typeof value === 'bigint' || typeof value === 'boolean' ? `${value}` : '';
}

/** A query as node:querystring writes it. */
function stringify(query) {
  const fields = [];
  for (const [key, value] of Object.entries(query)) {
    const name = encodeURIComponent(key);
    for (const one of Array.isArray(value) ? value : [value]) fields.push(`${name}=${encodeURIComponent(primitive(one))}`);
  }
  return fields.join('&');
}

function formatParts(parts) {
  const auth = parts.auth ? `${encodeURIComponent(parts.auth).replaceAll('%3A', ':')}@` : '';
  let protocol = parts.protocol || '';
  if (protocol && !protocol.endsWith(':')) protocol += ':';
  let pathname = (parts.pathname || '').replaceAll('#', '%23').replaceAll('?', '%3F');
  let hash = parts.hash || '';
  let host = '';
  if (parts.host) {
    host = auth + parts.host;
  } else if (parts.hostname) {
    const { hostname } = parts;
    const isBare = hostname.includes(':') && !(hostname.startsWith('[') && hostname.endsWith(']'));
    host = auth + (isBare ? `[${hostname}]` : hostname);
    if (parts.port) host += `:${parts.port}`;
  }
  const query = parts.query !== null && typeof parts.query === 'object' ? stringify(parts.query) : '';
  let search = (parts.search || (query && `?${query}`) || '').replaceAll('#', '%23');
  if (parts.slashes || SLASHED.has(protocol)) {
    if (parts.slashes || host) {
      if (pathname && !pathname.startsWith('/')) pathname = `/${pathname}`;
      host = `//${host}`;
    } else if (protocol.startsWith('file')) {
      host = '//';
    }
  }
  if (hash && !hash.startsWith('#')) hash = `#${hash}`;
  if (search && !search.startsWith('?')) search = `?${search}`;
  return protocol + host + pathname + search + hash;
}

function formatUrl(url, options = {}) {
  checkObject(options, 'options');
  const { auth, fragment, search, unicode } = options;
  if (unicode && url.hostname.includes('xn--')) throw unsupported('international hosts');
  const user = (auth ?? true) && (url.username || url.password)
    ? `${url.username}${url.password && `:${url.password}`}@`
    : '';
  const { href, host } = url;
  const start = `${url.protocol}//`;
  // Those without a host have no `//`.
  const before = host || href.startsWith(start) ? `${start}${user}${host}` : url.protocol;
  return `${before}${url.pathname}${search ?? true ? url.search : ''}${fragment ?? true ? url.hash : ''}`;
}

export function format(value, options = undefined) {
  if (typeof value === 'string') throw unsupported('a string');
  if (typeof value !== 'object' || value === null) {
    throw invalidArgumentType('urlObject', 'one of type object or string', value);
  }
  return value instanceof globalThis.URL ? formatUrl(value, options ?? {}) : formatParts(value);
}
