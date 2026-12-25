// node:querystring.

import { Buffer } from 'buffer';
import { codedError } from 'internal/errors';

const isHex = (code) =>
  (code >= 0x30 && code <= 0x39) || (code >= 0x41 && code <= 0x46) || (code >= 0x61 && code <= 0x66);

/** Decodes percent escapes and leaves alone what isn't one. */
export function unescapeBuffer(text, spaces) {
  const bytes = Buffer.allocUnsafe(text.length);
  let length = 0;
  for (let index = 0; index < text.length; index += 1) {
    let byte = text.charCodeAt(index);
    if (byte === 0x2b && spaces) byte = 0x20;
    else if (byte === 0x25 && isHex(text.charCodeAt(index + 1)) && isHex(text.charCodeAt(index + 2))) {
      byte = Number.parseInt(text.slice(index + 1, index + 3), 16);
      index += 2;
    }
    bytes[length] = byte;
    length += 1;
  }
  return bytes.subarray(0, length);
}

function decode(text, spaces) {
  try {
    return decodeURIComponent(text);
  } catch {
    return querystring.unescapeBuffer(text, spaces).toString();
  }
}
export { decode as unescape };

function encode(value) {
  const text = typeof value === 'object' ? String(value) : `${value}`;
  try {
    return encodeURIComponent(text);
  } catch {
    throw codedError(URIError, 'ERR_INVALID_URI', 'URI malformed');
  }
}
export { encode as escape };

function show(value) {
  if (typeof value === 'string') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? `${value}` : '';
  return typeof value === 'bigint' || typeof value === 'boolean' ? `${value}` : '';
}

export function stringify(source, separator = '&', equals = '=', options = undefined) {
  if (source === null || typeof source !== 'object') return '';
  const own = options?.encodeURIComponent;
  const escape = typeof own === 'function' ? own : querystring.escape;
  const pairs = [];
  for (const [key, value] of Object.entries(source)) {
    const start = `${escape(show(key))}${equals || '='}`;
    const values = Array.isArray(value) ? value : [value];
    pairs.push(...values.map((item) => start + escape(show(item))));
  }
  return pairs.join(separator || '&');
}

export function parse(source, separator = '&', equals = '=', options = undefined) {
  const result = { __proto__: null };
  if (typeof source !== 'string' || source.length === 0) return result;
  const limit = typeof options?.maxKeys === 'number' ? options.maxKeys : 1000;
  const own = options?.decodeURIComponent;
  const custom = typeof own === 'function' ? own : querystring.unescape;
  const isCustom = custom !== decode;
  const decoded = (text) => {
    if (text.length === 0 || (!isCustom && !text.includes('%') && !text.includes('+'))) return text;
    // A decoder of the program's sees a space as it would be escaped.
    const spaced = text.replaceAll('+', isCustom ? '%20' : ' ');
    if (!isCustom && !/%[\da-f]{2}/i.test(spaced)) return spaced;
    try {
      return custom(spaced);
    } catch {
      return querystring.unescape(spaced, true);
    }
  };
  const equalsText = String(equals || '=');
  let count = 0;
  let rest = source;
  const separatorText = String(separator || '&');
  while (rest !== undefined) {
    const end = rest.indexOf(separatorText);
    const pair = end === -1 ? rest : rest.slice(0, end);
    rest = end === -1 ? undefined : rest.slice(end + separatorText.length);
    if (pair.length > 0) {
      const at = pair.indexOf(equalsText);
      const key = decoded(at === -1 ? pair : pair.slice(0, at));
      const value = at === -1 ? '' : decoded(pair.slice(at + equalsText.length));
      const known = result[key];
      if (known === undefined) result[key] = value;
      else if (typeof known === 'string') result[key] = [known, value];
      else known.push(value);
    }
    if (pair.length > 0 || rest !== undefined) count += 1;
    if (limit > 0 && count === limit) break;
  }
  return result;
}

export { parse as decode, stringify as encode };

// Programs may replace `escape` and `unescape`.
const querystring = {
  unescapeBuffer,
  unescape: decode,
  escape: encode,
  stringify,
  encode: stringify,
  parse,
  decode: parse,
};
export default querystring;
