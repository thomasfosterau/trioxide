// Patterns of paths, as `fs.glob` and `path.matchesGlob` have them. They are those of minimatch,
// with the options that Node gives it.

export const GLOBSTAR = Symbol('**');

const CLASSES = {
  __proto__: null,
  alnum: '\\p{L}\\p{Nl}\\p{Nd}',
  alpha: '\\p{L}\\p{Nl}',
  ascii: '\\x00-\\x7f',
  blank: '\\p{Zs}\\t',
  cntrl: '\\p{Cc}',
  digit: '\\p{Nd}',
  graph: '\\x21-\\x7e',
  lower: '\\p{Ll}',
  print: '\\x20-\\x7e',
  punct: '\\p{P}',
  space: '\\p{Z}\\t\\r\\n\\v\\f',
  upper: '\\p{Lu}',
  word: '\\p{L}\\p{Nl}\\p{Nd}\\p{Pc}',
  xdigit: 'A-Fa-f0-9',
};

/** Where the bracket that opens at `start` closes, or -1. */
function closing(text, start, open, close) {
  let depth = 0;
  for (let i = start; i < text.length; i++) {
    if (text[i] === open) depth += 1;
    else if (text[i] === close && --depth === 0) return i;
  }
  return -1;
}

function splitOutside(text, separator, open, close) {
  const parts = [''];
  let depth = 0;
  for (const c of text) {
    if (c === open) depth += 1;
    else if (c === close) depth -= 1;
    if (c === separator && depth === 0) parts.push('');
    else parts[parts.length - 1] += c;
  }
  return parts;
}

// `{a,b}` and `{1..3}`

function range(text) {
  const found =
    /^(-?\d+)\.\.(-?\d+)(?:\.\.(-?\d+))?$/.exec(text) ?? /^([a-zA-Z])\.\.([a-zA-Z])(?:\.\.(-?\d+))?$/.exec(text);
  if (!found) return undefined;
  const [, first, last, by = '1'] = found;
  const isNumeric = /\d/.test(first);
  const [from, to] = isNumeric ? [Number(first), Number(last)] : [first.charCodeAt(0), last.charCodeAt(0)];
  const step = Math.max(Math.abs(Number(by)), 1);
  const width = [first, last].some((it) => /^-?0\d/.test(it)) ? Math.max(first.length, last.length) : 0;
  const items = [];
  for (let i = 0; i <= Math.abs(to - from); i += step) {
    const value = from <= to ? from + i : from - i;
    if (!isNumeric) items.push(String.fromCharCode(value));
    else if (value < 0) items.push(`-${String(-value).padStart(width - 1, '0')}`);
    else items.push(String(value).padStart(width, '0'));
  }
  return items;
}

function expand(pattern) {
  for (let start = pattern.indexOf('{'); start >= 0; start = pattern.indexOf('{', start + 1)) {
    const end = closing(pattern, start, '{', '}');
    if (end < 0 || pattern[start - 1] === '$') continue;
    const inner = pattern.slice(start + 1, end);
    const items = splitOutside(inner, ',', '{', '}');
    const all = items.length > 1 ? items.flatMap(expand) : range(inner);
    const before = pattern.slice(0, start);
    if (all === undefined) {
      // Only what is in it may have more.
      const rest = expand(pattern.slice(end + 1));
      return expand(inner).flatMap((own) => rest.map((after) => `${before}{${own}}${after}`));
    }
    const rest = expand(pattern.slice(end + 1));
    return all.flatMap((own) => rest.map((after) => `${before}${own}${after}`));
  }
  return [pattern];
}

// One part of a path

const escape = (text) => text.replace(/[\\^$.*+?()[\]{}|/]/g, '\\$&');
const escapeInClass = (text) => (text === '-' ? '\\-' : escape(text));

/** The source for `[…]` at `start`, and where that ends. */
function bracket(text, start) {
  let i = start + 1;
  const isNegated = text[i] === '!' || text[i] === '^';
  if (isNegated) i += 1;
  let source = '';
  for (let isFirst = true; i < text.length; isFirst = false) {
    if (text[i] === ']' && !isFirst) {
      // One that can't match anything matches nothing.
      if (source === '') return ['(?!)', i + 1];
      return [`[${isNegated ? '^' : ''}${source}]`, i + 1];
    }
    const named = /^\[:(\w+):\]/.exec(text.slice(i));
    if (named && named[1] in CLASSES) {
      source += CLASSES[named[1]];
      i += named[0].length;
      continue;
    }
    const [from] = text.slice(i);
    i += from.length;
    if (text[i] === '-' && i + 1 < text.length && text[i + 1] !== ']') {
      const [to] = text.slice(i + 1);
      i += 1 + to.length;
      if (from <= to) source += `${escapeInClass(from)}-${escapeInClass(to)}`;
    } else {
      source += escapeInClass(from);
    }
  }
  return undefined;
}

/** The source of a regular expression. What starts a name doesn't match a dot unless it is one. */
function sourceOf(text, isStart, after = '$') {
  let source = '';
  const guard = () => (isStart && source === '' ? '(?!\\.)' : '');
  for (let i = 0; i < text.length; ) {
    const c = text[i];
    const end = '?*+@!'.includes(c) && /^\([^)]/.test(text.slice(i + 1)) ? closing(text, i + 1, '(', ')') : -1;
    if (end >= 0) {
      const isFirst = isStart && source === '';
      const rest = sourceOf(text.slice(end + 1), false, after);
      const items = splitOutside(text.slice(i + 2, end), '|', '(', ')');
      const any = items.map((item) => sourceOf(item, isFirst && c !== '!', rest + after)).join('|');
      if (c === '!') return `${source}${guard()}(?:(?!(?:${any})${rest}${after})[^/]*?)${rest}`;
      return `${source}(?:${any})${c === '@' ? '' : c}${rest}`;
    }
    if (c === '*') {
      while (text[i] === '*') i += 1;
      // A name has at least one letter.
      source += `${guard()}${isStart && source === '' && i === text.length ? '[^/]+?' : '[^/]*?'}`;
      continue;
    }
    if (c === '?') {
      source += `${guard()}[^/]`;
      i += 1;
      continue;
    }
    const found = c === '[' ? bracket(text, i) : undefined;
    if (found) {
      // A dot in brackets is one that a pattern asks for.
      source += (found[0] === '[\\.]' ? '' : guard()) + found[0];
      i = found[1];
      continue;
    }
    source += escape(c);
    i += 1;
  }
  return source;
}

/** What a part of a pattern matches: itself if it's a string, or else what the expression does. */
function parsePart(text) {
  if (text === '**') return GLOBSTAR;
  const hasMagic = /[*?]|[+@!]\(.*\)|\[.*\]/s.test(text);
  if (!hasMagic) return text;
  return new RegExp(`^${sourceOf(text, true)}$`, 'su');
}

/** Leaves out what doesn't matter in a path or a pattern: `a/./b`, `a//b` and `a/../b`. */
function simplify(parts) {
  const own = [];
  for (const [i, part] of parts.entries()) {
    const isInner = i > 0 && i < parts.length - 1;
    if (isInner && (part === '.' || (part === '' && !(i === 1 && own[0] === '')))) continue;
    if (part === '..' && !['', '.', '..', '**', undefined].includes(own.at(-1))) {
      own.pop();
      // `a/../**` finds nothing outside of where it starts.
      if (own.length === 0 && parts[i + 1] === '**') own.push('.');
    } else {
      own.push(part);
    }
  }
  if (own[0] === '.' && own.length === 2 && ['.', ''].includes(own[1])) own.pop();
  return own.length > 0 ? own : [''];
}

const isRepeated = (part, i, parts) => part === '**' && parts[i - 1] === '**';

/** The parts of each of the patterns that one stands for: strings, expressions and `GLOBSTAR`. */
export function parseGlob(pattern, isWindows = process.platform === 'win32') {
  if (pattern === '') return [['']];
  // As Node has it, no character escapes another.
  const all = new Set(expand(pattern.replaceAll('\\', '/')));
  return [...all].map((own) => {
    const parts = simplify(own.split('/').filter((...it) => !isRepeated(...it))).map(parsePart);
    if (!isWindows && process.platform !== 'darwin') return parts;
    return parts.map((part) => (part instanceof RegExp ? new RegExp(part.source, 'isu') : part));
  });
}

export const matchesPart = (part, name) =>
  typeof part === 'string' ? part === name : name !== '.' && name !== '..' && part.test(name);

function matchesParts(names, parts) {
  let [at, i] = [0, 0];
  for (; i < parts.length; i++, at++) {
    if (parts[i] === GLOBSTAR) {
      const rest = parts.slice(i + 1);
      const left = names.slice(at);
      // It passes over no name that starts with a dot.
      const dot = left.findIndex((name) => name.startsWith('.'));
      if (rest.length === 0) return left.length > 0 && dot < 0;
      const most = dot < 0 ? left.length : dot;
      for (let skipped = 0; skipped <= most; skipped++) {
        if (matchesParts(left.slice(skipped), rest)) return true;
      }
      return false;
    }
    if (at >= names.length || !matchesPart(parts[i], names[at])) return false;
  }
  // The path of a directory may end with a slash.
  return at === names.length || (at === names.length - 1 && names[at] === '');
}

/** Whether a whole path matches one of these. */
export function matchesGlob(path, globs) {
  const names = simplify(path.split('/'));
  return globs.some((parts) => matchesParts(names, parts));
}
