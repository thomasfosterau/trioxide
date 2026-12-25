// The headers of HTTP/2: what programs may send, and the objects of what arrives.

import { validateHeaderName } from 'internal/http/messages';
import {
  connectAuthority,
  connectPath,
  connectScheme,
  connectionHeader,
  pseudoHeader,
  singleValue,
} from 'internal/http2/errors';

/** The key of the names whose values aren't to be remembered by what compresses headers. */
export const kSensitiveHeaders = Symbol('sensitiveHeaders');
export const kAuthority = Symbol('authority');
export const kProtocol = Symbol('protocol');

const PSEUDO_HEADERS = new Set([':status', ':method', ':authority', ':scheme', ':path', ':protocol']);

const SINGLE_VALUE = new Set([
  ...PSEUDO_HEADERS, 'access-control-allow-credentials', 'access-control-max-age',
  'access-control-request-method', 'age', 'authorization', 'content-encoding', 'content-language',
  'content-length', 'content-location', 'content-md5', 'content-range', 'content-type', 'date', 'dnt', 'etag',
  'expires', 'from', 'host', 'if-match', 'if-modified-since', 'if-none-match', 'if-range',
  'if-unmodified-since', 'last-modified', 'location', 'max-forwards', 'proxy-authorization', 'range', 'referer',
  'retry-after', 'tk', 'upgrade-insecure-requests', 'user-agent', 'x-content-type-options',
]);

/** Headers of a connection, which HTTP/2 has other means for. */
const CONNECTION = new Set([
  'connection', 'upgrade', 'http2-settings', 'keep-alive', 'proxy-connection', 'transfer-encoding',
]);

// Which pseudo-headers a request, a response and trailers may have

export function checkRequestPseudo(name) {
  if (!PSEUDO_HEADERS.has(name)) throw pseudoHeader(name);
}

export function checkResponsePseudo(name) {
  if (name !== ':status') throw pseudoHeader(name);
}

export function checkTrailerPseudo(name) {
  throw pseudoHeader(name);
}

/** Without `:authority` a request can say the same with `host`. */
export const authorityOf = (headers) => headers[':authority'] ?? headers.host;

/** Checks headers, from an object or from a list of names and values in turn, and writes them as
 * `native:http2` reads them: the pseudo-headers first. */
export function writeHeaders(source, checkPseudo) {
  const sensitive = (source[kSensitiveHeaders] ?? []).map((name) => name.toLowerCase());
  const seen = new Set();
  let first = '';
  let rest = '';
  const add = (key, given) => {
    if (given === undefined || key === '') return;
    const name = key.toLowerCase();
    const values = Array.isArray(given) ? given : [given];
    if (values.length === 0) return;
    if (SINGLE_VALUE.has(name)) {
      if (values.length > 1 || seen.has(name)) throw singleValue(name);
      seen.add(name);
    }
    const flag = sensitive.includes(name) ? '\x01' : '\0';
    const isPseudo = name[0] === ':';
    if (isPseudo) checkPseudo(name);
    else {
      validateHeaderName(name);
      const isTrailersOnly = name === 'te' && (values.length > 1 || String(values[0]) !== 'trailers');
      if (CONNECTION.has(name) || isTrailersOnly) throw connectionHeader(name);
    }
    for (const value of values) {
      const text = `${name}\0${value}\0${flag}`;
      if (isPseudo) first += text;
      else rest += text;
    }
  };
  if (Array.isArray(source)) for (let i = 0; i < source.length; i += 2) add(source[i], source[i + 1]);
  else for (const key of Object.keys(source)) add(key, source[key]);
  return first + rest;
}

/** A request's headers, with those that the program left out, and what else its stream needs. */
export function requestHeaders(given, session) {
  const isList = Array.isArray(given);
  const own = isList ? {} : Object.assign({ __proto__: null }, given);
  if (isList) {
    for (let i = 0; i < given.length; i += 2) {
      if (given[i][0] === ':') own[given[i].toLowerCase()] = given[i + 1];
    }
  }
  const added = [];
  const fill = (name, value) => {
    own[name] = value;
    added.push(name, value);
  };
  if (own[':method'] === undefined) fill(':method', 'GET');
  if (own[':method'] === 'CONNECT' && own[':protocol'] === undefined) {
    if (own[':authority'] === undefined) throw connectAuthority();
    if (own[':scheme'] !== undefined) throw connectScheme();
    if (own[':path'] !== undefined) throw connectPath();
  } else {
    if (authorityOf(own) === undefined) fill(':authority', session[kAuthority]);
    if (own[':scheme'] === undefined) fill(':scheme', session[kProtocol].slice(0, -1));
    if (own[':path'] === undefined) fill(':path', '/');
  }
  let headers = own;
  if (isList) {
    headers = added.length > 0 ? [...added, ...given] : given;
    if (given[kSensitiveHeaders] !== undefined) headers[kSensitiveHeaders] = given[kSensitiveHeaders];
  }
  return {
    headers,
    text: writeHeaders(headers, checkRequestPseudo),
    origin: `${own[':scheme']}://${authorityOf(own)}`,
    method: own[':method'],
  };
}

/** The object of headers that arrived. */
export function headersObject(list, sensitive) {
  const headers = { __proto__: null };
  for (let i = 0; i < list.length; i += 2) {
    const name = list[i];
    const value = name === ':status' ? list[i + 1] | 0 : list[i + 1];
    const existing = headers[name];
    if (name === 'set-cookie') {
      if (existing === undefined) headers[name] = [value];
      else existing.push(value);
    } else if (existing === undefined) headers[name] = value;
    else if (!SINGLE_VALUE.has(name)) headers[name] = `${existing}${name === 'cookie' ? ';' : ','} ${value}`;
  }
  headers[kSensitiveHeaders] = sensitive;
  return headers;
}
