// FormData (XMLHttpRequest Standard §4.3), and `multipart/form-data` (RFC 7578).

import { Blob, File, blobOf } from 'internal/blob';
import {
  defineIterable, illegalInvocation, notConvertible, requireArguments, toUSVString,
} from 'internal/fetch/webidl';
import { is_token as isToken } from 'native:http';
import { custom, defineClone, defineInterface } from 'internal/streams/common';
import { from_string, to_string } from 'native:buffer';

let entriesOf;

export class FormData {
  /** Pairs of a name and a value. */
  #entries = [];

  static {
    entriesOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#entries in value)) throw illegalInvocation();
      return value.#entries;
    };
  }

  constructor(form) {
    if (form !== undefined) throw notConvertible('FormData constructor', 'Argument 1', ['undefined']);
  }

  append(name, value, filename = undefined) {
    const entries = entriesOf(this);
    entries.push(toEntry(arguments, 'append'));
  }

  delete(name) {
    const entries = entriesOf(this);
    requireArguments(arguments.length, 1, 'FormData.delete');
    const own = toUSVString(name);
    this.#entries = entries.filter(([key]) => key !== own);
  }

  get(name) {
    const entries = entriesOf(this);
    requireArguments(arguments.length, 1, 'FormData.get');
    const own = toUSVString(name);
    const entry = entries.find(([key]) => key === own);
    return entry === undefined ? null : entry[1];
  }

  getAll(name) {
    const entries = entriesOf(this);
    requireArguments(arguments.length, 1, 'FormData.getAll');
    const own = toUSVString(name);
    return entries.filter(([key]) => key === own).map(([, value]) => value);
  }

  has(name) {
    const entries = entriesOf(this);
    requireArguments(arguments.length, 1, 'FormData.has');
    const own = toUSVString(name);
    return entries.some(([key]) => key === own);
  }

  set(name, value, filename = undefined) {
    const entries = entriesOf(this);
    const entry = toEntry(arguments, 'set');
    const index = entries.findIndex(([key]) => key === entry[0]);
    if (index === -1) {
      entries.push(entry);
      return;
    }
    entries[index] = entry;
    this.#entries = entries.filter(([key], at) => at <= index || key !== entry[0]);
  }

  [custom](depth, options, inspect) {
    const state = {};
    for (const [name, value] of entriesOf(this)) {
      if (!state[name]) state[name] = value;
      else if (Array.isArray(state[name])) state[name].push(value);
      else state[name] = [state[name], value];
    }
    return `FormData ${inspect(state, { ...options, depth: options.depth ?? depth })}`;
  }
}
defineIterable(FormData, (value) => entriesOf(value));
defineInterface(FormData, ['append', 'delete', 'get', 'getAll', 'has', 'set']);
defineClone(FormData, null);

export function isFormData(value) {
  return value instanceof FormData;
}

function toEntry(args, method) {
  requireArguments(args.length, 2, `FormData.${method}`);
  const [name, value, filename] = args;
  const isBlob = blobOf(value) !== undefined;
  if (args.length === 3 && !isBlob) {
    throw new TypeError(`Failed to execute '${method}' on 'FormData': parameter 2 is not of type 'Blob'`);
  }
  if (!isBlob) return [toUSVString(name), toUSVString(value)];
  let file = value instanceof File ? value : new File([value], 'blob', { type: value.type });
  if (args.length === 3) {
    file = new File([file], toUSVString(filename), { type: file.type, lastModified: file.lastModified });
  }
  return [toUSVString(name), file];
}

const encode = (text) => new TextEncoder().encode(text);
const escape = (text) => text.replace(/\n/g, '%0A').replace(/\r/g, '%0D').replace(/"/g, '%22');
const withLineFeeds = (text) => text.replace(/\r?\n|\r/g, '\r\n');

/** The parts of the body, bytes or files, and its type. */
export function toMultipart(form) {
  const boundary = `----formdata-undici-0${`${Math.floor(Math.random() * 1e11)}`.padStart(11, '0')}`;
  const prefix = `--${boundary}\r\nContent-Disposition: form-data`;
  const parts = [];
  for (const [name, value] of form) {
    const start = `${prefix}; name="${escape(withLineFeeds(name))}"`;
    if (typeof value === 'string') {
      parts.push(encode(`${start}\r\n\r\n${withLineFeeds(value)}\r\n`));
    } else {
      const filename = value.name ? `; filename="${escape(value.name)}"` : '';
      const type = value.type || 'application/octet-stream';
      parts.push(encode(`${start}${filename}\r\nContent-Type: ${type}\r\n\r\n`), value, encode('\r\n'));
    }
  }
  parts.push(encode(`--${boundary}--\r\n`));
  return { parts, type: `multipart/form-data; boundary=${boundary}` };
}

const DISPOSITION = 'form-data; name="';

/** Parses a body, or returns nothing if it is malformed. It is read as Latin-1, so an index in
 * the text is one in the bytes. */
export function parseMultipart(bytes, boundary) {
  if (boundary === undefined) return undefined;
  const delimiter = to_string(encode(`--${boundary}`), 'latin1');
  const text = to_string(bytes, 'latin1').replace(/(?:\r\n)+$/, '');
  const form = new FormData();
  let at = 0;
  while (text.startsWith('\r\n', at)) at += 2;
  for (;;) {
    if (!text.startsWith(delimiter, at)) return undefined;
    at += delimiter.length;
    if (at === text.length - 2 && text.endsWith('--')) return form;
    if (!text.startsWith('\r\n', at)) return undefined;
    const part = parseHeaders(text, at + 2);
    if (part === undefined) return undefined;
    const end = text.indexOf(`\r\n${delimiter}`, part.end);
    if (end === -1) return undefined;
    let content = bytes.subarray(part.end, end);
    if (part.encoding === 'base64') content = from_string(to_string(content, 'latin1'), 'base64');
    if (part.filename === undefined) {
      form.append(part.name, decode(content));
    } else {
      form.append(part.name, new File([content], part.filename, { type: part.type ?? 'text/plain' }));
    }
    at = end + 2;
  }
}

/** Reads the headers of a part. `end` is where its content starts. */
function parseHeaders(text, start) {
  const part = { name: undefined, filename: undefined, type: undefined, encoding: undefined, end: 0 };
  let at = start;
  while (!text.startsWith('\r\n', at)) {
    const end = text.indexOf('\r\n', at);
    const colon = text.indexOf(':', at);
    if (end === -1 || colon === -1 || colon > end) return undefined;
    const name = trim(text.slice(at, colon));
    const value = trim(text.slice(colon + 1, end));
    if (!isToken(name)) return undefined;
    switch (name.toLowerCase()) {
      case 'content-disposition':
        if (!readDisposition(part, value)) return undefined;
        break;
      case 'content-type':
        part.type = value;
        break;
      case 'content-transfer-encoding':
        part.encoding = value;
        break;
      default:
    }
    at = end + 2;
  }
  if (part.name === undefined) return undefined;
  part.end = at + 2;
  return part;
}

function readDisposition(part, value) {
  if (!value.startsWith(DISPOSITION)) return false;
  const nameEnd = value.indexOf('"', DISPOSITION.length);
  if (nameEnd === -1) return false;
  part.name = unescape(value.slice(DISPOSITION.length, nameEnd));
  part.filename = undefined;
  const rest = value.slice(nameEnd + 1);
  if (!rest.startsWith('; filename')) return true;
  const filename = /^; filename\*?="([^"]*)"/.exec(rest);
  if (filename === null) return false;
  part.filename = unescape(filename[1]);
  return true;
}

const trim = (text) => text.replace(/^[\t ]+|[\t ]+$/g, '');

function unescape(text) {
  return decode(from_string(text, 'latin1')).replace(/%0A/gi, '\n').replace(/%0D/gi, '\r').replace(/%22/g, '"');
}

function decode(bytes) {
  return new TextDecoder().decode(bytes);
}
