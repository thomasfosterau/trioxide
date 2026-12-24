// The colours of `util.inspect` and `util.styleText`.

import { checkBoolean, checkString, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { provide } from 'internal/optional';
import { hasColors } from 'internal/util/colors';

const FOREGROUND = 39;
const BACKGROUND = 49;
const names = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'];
const capitalized = (name) => name[0].toUpperCase() + name.slice(1);
const each = (from, close, rename) =>
  Object.fromEntries(names.map((name, index) => [rename(name), [from + index, close]]));

/** The code that starts each style and the one that ends it. */
const colors = {
  __proto__: null,
  reset: [0, 0],
  bold: [1, 22],
  dim: [2, 22],
  italic: [3, 23],
  underline: [4, 24],
  blink: [5, 25],
  inverse: [7, 27],
  hidden: [8, 28],
  strikethrough: [9, 29],
  doubleunderline: [21, 24],
  ...each(30, FOREGROUND, (name) => name),
  ...each(40, BACKGROUND, (name) => `bg${capitalized(name)}`),
  framed: [51, 54],
  overlined: [53, 55],
  ...each(90, FOREGROUND, (name) => (name === 'black' ? 'gray' : `${name}Bright`)),
  ...each(100, BACKGROUND, (name) => (name === 'black' ? 'bgGray' : `bg${capitalized(name)}Bright`)),
};
const aliases = {
  grey: 'gray',
  blackBright: 'gray',
  bgGrey: 'bgGray',
  bgBlackBright: 'bgGray',
  faint: 'dim',
  crossedout: 'strikethrough',
  strikeThrough: 'strikethrough',
  crossedOut: 'strikethrough',
  conceal: 'hidden',
  swapColors: 'inverse',
  swapcolors: 'inverse',
  doubleUnderline: 'doubleunderline',
};
for (const [alias, name] of Object.entries(aliases)) {
  Object.defineProperty(colors, alias, {
    get() {
      return this[name];
    },
    set(value) {
      this[name] = value;
    },
    configurable: true,
  });
}

const styles = {
  __proto__: null,
  special: 'cyan',
  number: 'yellow',
  bigint: 'yellow',
  boolean: 'yellow',
  undefined: 'grey',
  null: 'bold',
  string: 'green',
  symbol: 'green',
  date: 'magenta',
  regexp: 'red',
  module: 'underline',
};

const code = (number) => `\x1b[${number}m`;
const isStream = (value) =>
  typeof value?.pipe === 'function' ||
  typeof value?.write === 'function' ||
  typeof value?.getReader === 'function' ||
  typeof value?.getWriter === 'function';

export function styleText(format, text, options = {}) {
  const { validateStream = true, stream = process.stdout } = options;
  checkString(text, 'text');
  checkBoolean(validateStream, 'options.validateStream');
  if (validateStream && !isStream(stream)) {
    throw invalidArgumentType('stream', 'an instance of ReadableStream, WritableStream, or Stream', stream);
  }
  const isPlain = validateStream && !hasColors(stream);
  const pairs = [];
  for (const name of Array.isArray(format) ? format : [format]) {
    if (name === 'none') continue;
    if (colors[name] == null) {
      const known = Object.keys(colors).map((own) => `'${own}'`);
      throw invalidArgumentValue('format', name, `must be one of: ${known.join(', ')}`);
    }
    pairs.push(colors[name]);
  }
  if (isPlain) return text;
  let result = text;
  for (const [start, end] of pairs) {
    // A style that ends inside starts again after it.
    const isShared = end === 22;
    const inside = result;
    result = inside.replaceAll(code(end), (match, at) => {
      if (at + match.length >= inside.length) return match;
      return isShared ? match + code(start) : code(start);
    });
  }
  const opening = pairs.map(([start]) => code(start)).join('');
  const closing = pairs.map(([, end]) => code(end)).reverse().join('');
  return opening + result + closing;
}

provide('style', { colors, styles, styleText });
