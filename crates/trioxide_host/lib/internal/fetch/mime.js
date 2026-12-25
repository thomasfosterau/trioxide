// MIME types (https://mimesniff.spec.whatwg.org).

import { is_token as isToken } from 'native:http';

const QUOTABLE = /^[\t\u0020-\u007e\u0080-\u00ff]*$/;

const trimEnd = (text) => text.replace(/[\t\n\r ]+$/, '');
const trim = (text) => trimEnd(text.replace(/^[\t\n\r ]+/, ''));

/** The end of a quoted string that starts at `start`, and what it says. */
function readQuoted(text, start) {
  let value = '';
  let at = start + 1;
  while (at < text.length) {
    const char = text[at++];
    if (char === '"') break;
    if (char === '\\') value += at < text.length ? text[at++] : '\\';
    else value += char;
  }
  return { value, end: at };
}

/** `{ essence, parameters }`, or nothing if it is malformed. */
export function parseType(input) {
  const text = trim(input);
  const slash = text.indexOf('/');
  if (slash === -1 || !isToken(text.slice(0, slash))) return undefined;
  let at = text.indexOf(';', slash);
  if (at === -1) at = text.length;
  const subtype = trimEnd(text.slice(slash + 1, at));
  if (!isToken(subtype)) return undefined;
  const parameters = new Map();
  while (at < text.length) {
    at++;
    while (/[\t\n\r ]/.test(text[at] ?? '')) at++;
    const start = at;
    while (at < text.length && text[at] !== ';' && text[at] !== '=') at++;
    const name = text.slice(start, at).toLowerCase();
    if (at >= text.length) break;
    if (text[at] === ';') continue;
    at++;
    let value;
    if (text[at] === '"') {
      const quoted = readQuoted(text, at);
      value = quoted.value;
      at = text.indexOf(';', quoted.end);
      if (at === -1) at = text.length;
    } else {
      let end = text.indexOf(';', at);
      if (end === -1) end = text.length;
      value = trimEnd(text.slice(at, end));
      at = end;
      if (value === '') continue;
    }
    if (isToken(name) && QUOTABLE.test(value) && !parameters.has(name)) parameters.set(name, value);
  }
  return { essence: `${text.slice(0, slash)}/${subtype}`.toLowerCase(), parameters };
}

export function serializeType({ essence, parameters }) {
  let text = essence;
  for (const [name, value] of parameters) {
    text += `;${name}=${isToken(value) ? value : `"${value.replace(/(["\\])/g, '\\$1')}"`}`;
  }
  return text;
}

/** Splits the value of a header at its commas, but for those in quotes. */
function splitValue(text) {
  const values = [];
  let start = 0;
  let at = 0;
  while (at < text.length) {
    if (text[at] === '"') {
      at = readQuoted(text, at).end;
    } else if (text[at] === ',') {
      values.push(text.slice(start, at));
      start = ++at;
    } else {
      at++;
    }
  }
  if (start < text.length) values.push(text.slice(start));
  return values.map((value) => value.replace(/^[\t ]+|[\t ]+$/g, ''));
}

/** "Extract a MIME type" from a header list (Fetch Standard §2.2.2). */
export function typeOf(headers) {
  const header = headers.get('content-type');
  if (header === null) return undefined;
  let charset;
  let essence;
  let type;
  for (const value of splitValue(header)) {
    const own = parseType(value);
    if (own === undefined || own.essence === '*/*') continue;
    type = own;
    if (type.essence !== essence) {
      charset = type.parameters.get('charset');
      essence = type.essence;
    } else if (!type.parameters.has('charset') && charset !== undefined) {
      type.parameters.set('charset', charset);
    }
  }
  return type;
}
