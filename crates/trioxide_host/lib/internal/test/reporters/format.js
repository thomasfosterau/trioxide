// What the reporters share.

import { hasColors, palette } from 'internal/util/colors';
import { inspect } from 'util';

export const SYMBOLS = {
  __proto__: null,
  'test:fail': '\u2716 ',
  'test:pass': '\u2714 ',
  'test:diagnostic': '\u2139 ',
  'arrow:right': '\u25B6 ',
  'hyphen:minus': '\uFE63 ',
};

let codes;

export function colors() {
  if (codes === undefined) {
    const isColored = hasColors(process.stderr);
    codes = { ...palette(isColored), yellow: isColored ? '\x1b[33m' : '', reset: isColored ? '\x1b[0m' : '' };
  }
  return codes;
}

const KINDS = {
  __proto__: null,
  'test:fail': 'red',
  'test:pass': 'green',
  'test:diagnostic': 'blue',
  info: 'blue',
  warn: 'yellow',
  error: 'red',
};

export const colorOf = (kind) => colors()[KINDS[kind]];

export const indent = (nesting) => '  '.repeat(nesting);

function formatError(error, indentation) {
  if (!error) return '';
  const shown = inspect(error.code === 'ERR_TEST_FAILURE' ? error.cause : error, {
    colors: hasColors(process.stdout),
    breakLength: Infinity,
  });
  return `\n${indentation}  ${shown.split(/\r?\n/).join(`\n${indentation}  `)}\n`;
}

const reasonOf = (reason, otherwise) => ` # ${typeof reason === 'string' && reason.length > 0 ? reason : otherwise}`;

export function formatTest(type, data, prefix = '', indentation = '', hasChildren = false, showsError = true) {
  const { gray, white } = colors();
  const { details, name, skip, todo } = data;
  let color = colorOf(type) ?? white;
  let symbol = SYMBOLS[type] ?? ' ';
  let title = `${name}${details?.duration_ms ? ` ${gray}(${details.duration_ms}ms)${white}` : ''}`;
  if (skip !== undefined) title += reasonOf(skip, 'SKIP');
  else if (todo !== undefined) title += reasonOf(todo, 'TODO');
  let error = showsError ? formatError(details?.error, indentation) : '';
  if (hasChildren) error = !error || details?.error?.failureType === 'subtestsFailed' ? '' : `\n${error}`;
  if (skip !== undefined) {
    color = gray;
    symbol = SYMBOLS['hyphen:minus'];
  }
  return `${prefix}${indentation}${color}${symbol}${title}${white}${error}`;
}
