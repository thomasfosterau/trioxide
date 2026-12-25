// `util.MIMEType` and `util.MIMEParams`.

import { codedError } from 'internal/errors';
import { provide } from 'internal/optional';

const NOT_TOKEN = /[^!#$%&'*+\-.^_`|~A-Za-z0-9]/;
const NOT_QUOTABLE = /[^\t\u0020-~\u0080-\u00FF]/;

const lowercase = (text) => text.replace(/[A-Z]/g, (letter) => letter.toLowerCase());
const trimEnd = (text) => text.replace(/[\r\n\t ]*$/, '');

function check(kind, text, invalid = NOT_TOKEN, mayBeEmpty = false, shown = text) {
  const at = text.search(invalid);
  if (at === -1 && (mayBeEmpty || text !== '')) return text;
  const where = at === -1 ? '' : ` at ${at}`;
  throw codedError(
    TypeError,
    'ERR_INVALID_MIME_SYNTAX',
    `The MIME syntax for a ${kind} in ${JSON.stringify(shown)} is invalid${where}`,
  );
}

/** Reads the parameters after the type. What isn't valid is left out. */
function parseParameters(source) {
  const result = new Map();
  const text = trimEnd(source);
  let position = 0;
  while (position < text.length) {
    const [, spaces, rawName] = /^([\r\n\t ]*)([^;=]*)/.exec(text.slice(position));
    position += spaces.length + rawName.length;
    const mark = text[position];
    position += 1;
    if (mark === ';') continue;
    if (position >= text.length) break;
    let value;
    if (text[position] === '"') {
      const [quoted, inside, end] = /^"((?:\\[^]|[^"\\])*)(\\$|"|$)/.exec(text.slice(position));
      value = inside.replace(/\\([^])/g, '$1') + (end === '\\' ? '\\' : '');
      position += quoted.length;
    } else {
      const [raw] = /^[^;]*/.exec(text.slice(position));
      position += raw.length;
      value = trimEnd(raw);
      if (value === '') {
        position += 1;
        continue;
      }
    }
    position += 1;
    const name = lowercase(rawName);
    if (name !== '' && !NOT_TOKEN.test(name) && !NOT_QUOTABLE.test(value) && !result.has(name)) {
      result.set(name, value);
    }
  }
  return result;
}

const encode = (value) =>
  value !== '' && !NOT_TOKEN.test(value) ? value : `"${value.replace(/["\\]/g, '\\$&')}"`;

let parsed;

export class MIMEParams {
  #values = new Map();

  static {
    parsed = (source) => {
      const params = new MIMEParams();
      params.#values = parseParameters(source);
      return params;
    };
  }

  delete(name) {
    this.#values.delete(name);
  }

  get(name) {
    return this.#values.get(name) ?? null;
  }

  has(name) {
    return this.#values.has(name);
  }

  set(name, value) {
    const [key, text] = [`${name}`, `${value}`];
    check('parameter name', key);
    check('parameter value', text, NOT_QUOTABLE, true);
    this.#values.set(key, text);
  }

  *entries() {
    yield* this.#values.entries();
  }

  *keys() {
    yield* this.#values.keys();
  }

  *values() {
    yield* this.#values.values();
  }

  toString() {
    return [...this.#values].map(([name, value]) => `${name}=${encode(value)}`).join(';');
  }
}
const hidden = (value) => ({ value, writable: true, configurable: true });
Object.defineProperties(MIMEParams.prototype, {
  [Symbol.iterator]: hidden(MIMEParams.prototype.entries),
  toJSON: hidden(MIMEParams.prototype.toString),
});

export class MIMEType {
  #type;
  #subtype;
  #params;

  constructor(input) {
    const source = `${input}`;
    const [, spaces, type, slash] = /^([\r\n\t ]*)([^/]*)(\/?)/.exec(source);
    // Without a slash there is no type.
    check('type', slash === '' && !NOT_TOKEN.test(type) ? '' : type, NOT_TOKEN, false, source);
    const start = spaces.length + type.length + 1;
    const [subtype] = /^[^;]*/.exec(source.slice(start));
    this.#type = lowercase(type);
    this.#subtype = lowercase(check('subtype', trimEnd(subtype), NOT_TOKEN, false, source));
    this.#params = parsed(source.slice(start + subtype.length + 1));
  }

  get type() {
    return this.#type;
  }

  set type(value) {
    this.#type = lowercase(check('type', `${value}`));
  }

  get subtype() {
    return this.#subtype;
  }

  set subtype(value) {
    this.#subtype = lowercase(check('subtype', `${value}`));
  }

  get essence() {
    return `${this.#type}/${this.#subtype}`;
  }

  get params() {
    return this.#params;
  }

  toString() {
    const params = `${this.#params}`;
    return params === '' ? this.essence : `${this.essence};${params}`;
  }
}
Object.defineProperty(MIMEType.prototype, 'toJSON', hidden(MIMEType.prototype.toString));

provide('mime', { MIMEParams, MIMEType });
