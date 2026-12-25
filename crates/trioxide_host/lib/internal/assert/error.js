// `AssertionError` of node:assert, and how it describes what differs.

import { checkObject } from 'internal/errors';
import { hasColors, palette } from 'internal/util/colors';
import { DELETE, INSERT, KEEP, shortestEdit } from 'internal/util/diff';
import { inspect } from 'util';

const DESCRIPTIONS = {
  __proto__: null,
  deepStrictEqual: 'Expected values to be strictly deep-equal:',
  partialDeepStrictEqual: 'Expected values to be partially and strictly deep-equal:',
  strictEqual: 'Expected values to be strictly equal:',
  strictEqualObject: 'Expected "actual" to be reference-equal to "expected":',
  deepEqual: 'Expected values to be loosely deep-equal:',
  notDeepStrictEqual: 'Expected "actual" not to be strictly deep-equal to:',
  notStrictEqual: 'Expected "actual" to be strictly unequal to:',
  notStrictEqualObject: 'Expected "actual" not to be reference-equal to "expected":',
  notDeepEqual: 'Expected "actual" not to be loosely deep-equal to:',
  notIdentical: 'Values have same structure but are not reference-equal:',
  notDeepEqualUnequal: 'Expected values not to be loosely deep-equal:',
};
/** The operators whose error shows what differs even with a message of the program's. */
const SHOWS_DIFFERENCE = ['deepStrictEqual', 'strictEqual', 'partialDeepStrictEqual'];

/** How many equal lines in a row are shown. */
const SHOWN_LINES = 5;

const isObject = (value) => typeof value === 'object' && value !== null;

let colors = palette(false);

function show(value) {
  return inspect(value, {
    compact: false,
    customInspect: false,
    depth: 1000,
    maxArrayLength: Infinity,
    sorted: true,
    getters: true,
  });
}

function shorten(text, most, isFull) {
  return text.length > most && !isFull ? `${text.slice(0, most - 3)}...` : text;
}

/** The two values above each other, with a mark where strings start to differ. */
function stacked(actual, expected) {
  const { green, red, white } = colors;
  let text = `\n${green}+${white} ${actual}\n${red}- ${white}${expected}`;
  const width = process.stderr.isTTY ? process.stderr.columns : 80;
  if (actual.length + expected.length <= width) {
    const index = [...actual].findIndex((_, at) => actual[at] !== expected[at]);
    if (index >= 3) text += `\n${' '.repeat(index + 2)}^`;
  }
  return text;
}

/** For two values that take a line each. */
function describeLines(actual, expected, shownActual, shownExpected) {
  const areStrings = typeof actual === 'string' && typeof expected === 'string';
  const quotes = 2 * [actual, expected].filter((value) => typeof value === 'string').length;
  const areShort = shownActual.length + shownExpected.length - quotes <= 12;
  if (areShort && (actual !== 0 || expected !== 0)) {
    return { header: '', text: `${shownActual} !== ${shownExpected}` };
  }
  const { green, red, white } = colors;
  if (areStrings && green !== '') {
    const characters = shortestEdit(shownActual.split(''), shownExpected.split(''))
      .reverse()
      .map(([step, item]) => `${step === INSERT ? green : step === DELETE ? red : white}${item}${white}`);
    return { header: `${green}actual${white} ${red}expected${white}`, text: `\n${characters.join('')}` };
  }
  return { text: stacked(shownActual, shownExpected) };
}

function describeSteps(steps, operator) {
  const { blue, gray, green, red, white } = colors;
  const lines = [];
  let isCut = false;
  let kept = [];
  const flush = () => {
    const shown = kept.slice(0, SHOWN_LINES);
    const rest = kept.slice(SHOWN_LINES);
    lines.push(...shown.map((line) => `${white}  ${line}`));
    if (rest.length > 2) {
      isCut = true;
      lines.push(`${blue}...${white}`);
      rest.splice(0, rest.length - 1);
    }
    lines.push(...rest.map((line) => `${white}  ${line}`));
    kept = [];
  };
  for (const [step, line] of steps) {
    if (step === KEEP) {
      kept.push(line);
      continue;
    }
    flush();
    if (step === DELETE) lines.push(`${red}-${white} ${line}`);
    // What only `actual` has is fine if it may have more.
    else if (operator === 'partialDeepStrictEqual') lines.push(`${gray}${gray === '' ? '+' : ' '} ${line}${white}`);
    else lines.push(`${green}+${white} ${line}`);
  }
  // Nothing follows the last lines, so what is left out of them isn't said.
  lines.push(...kept.slice(0, SHOWN_LINES).map((line) => `${white}  ${line}`));
  return { isCut, text: `\n${lines.join('\n').trimEnd()}` };
}

/** The message of an operator that shows what differs. */
function describeDifference({ actual, expected, message, operator, isFull }) {
  const { gray, green, red, white } = colors;
  const shown = [show(actual), show(expected)];
  const [actualLines, expectedLines] = shown.map((text) => text.split('\n'));
  let header = `${green}+ actual${white} ${red}- expected${white}`;
  let text;
  let isCut = false;
  let description = operator;
  const areObjects = isObject(actual) && isObject(expected);
  if (operator === 'strictEqual' && (areObjects || (typeof actual === 'function' && typeof expected === 'function'))) {
    description = 'strictEqualObject';
  }
  if (actualLines.length === 1 && expectedLines.length === 1 && !areObjects) {
    const simple = describeLines(actual, expected, ...shown);
    text = simple.text;
    header = simple.header ?? header;
  } else if (shown[0] === shown[1]) {
    description = 'notIdentical';
    header = '';
    isCut = actualLines.length > 50 && !isFull;
    text = isCut ? `${actualLines.slice(0, 50).join('\n')}\n...}` : shown[0];
  } else {
    const steps = shortestEdit(actualLines, expectedLines, isObject(actual)).reverse();
    ({ text, isCut } = describeSteps(steps, description));
    if (description === 'partialDeepStrictEqual') {
      header = `${gray}${gray === '' ? '+ ' : ''}actual${white} ${red}- expected${white}`;
    }
  }
  const title = message || DESCRIPTIONS[description];
  return `${title}\n${header}${isCut ? '\n... Skipped lines' : ''}\n${text}\n`;
}

/** The message of an operator that fails because the values are equal. */
function describeEqual(actual, operator, isFull) {
  let title = DESCRIPTIONS[operator];
  if (operator === 'notStrictEqual' && (isObject(actual) || typeof actual === 'function')) {
    title = DESCRIPTIONS.notStrictEqualObject;
  }
  let lines = show(actual).split('\n');
  if (lines.length > 50 && !isFull) lines = [...lines.slice(0, 46), `${colors.blue}...${colors.white}`];
  if (lines.length > 1) return `${title}\n\n${lines.join('\n')}\n`;
  return `${title}${lines[0].length > 5 ? '\n\n' : ' '}${lines[0]}`;
}

function describe({ actual, expected, operator, isFull }) {
  const shown = [show(actual), show(expected)];
  if (operator === 'notDeepEqual' && shown[0] === shown[1]) {
    return shorten(`${DESCRIPTIONS.notDeepEqual}\n\n${shown[0]}`, 1024, isFull);
  }
  const [one, other] = shown.map((text) => shorten(text, 512, isFull));
  if (operator === 'deepEqual') {
    return `${DESCRIPTIONS.deepEqual}\n\n${one}\n\nshould loosely deep-equal\n\n${other}`;
  }
  if (operator === 'notDeepEqual') {
    return `${DESCRIPTIONS.notDeepEqualUnequal}\n\n${one}\n\nshould not loosely deep-equal\n\n${other}`;
  }
  return `${one} ${operator} ${other}`;
}

/** An error as it is now, whatever happens to it later. */
function copyError(source) {
  const copy = Object.assign(Object.create(Object.getPrototypeOf(source)), source);
  Object.defineProperty(copy, 'message', { value: source.message });
  if (Object.hasOwn(source, 'cause')) {
    const { cause } = source;
    Object.defineProperty(copy, 'cause', { value: cause instanceof Error ? copyError(cause) : cause });
  }
  return copy;
}

function messageOf(options) {
  const { message, operator } = options;
  if (SHOWS_DIFFERENCE.includes(operator)) return describeDifference(options);
  if (message != null) return String(message);
  if (operator === 'notDeepStrictEqual' || operator === 'notStrictEqual') {
    return describeEqual(options.actual, operator, options.isFull);
  }
  return describe(options);
}

/** Long strings are cut when an error is shown. */
function cut(value) {
  if (typeof value !== 'string') return value;
  const lines = value.split('\n', 11);
  if (lines.length > 10) return `${lines.slice(0, 10).join('\n')}\n...`;
  return value.length > 512 ? `${value.slice(512)}...` : value;
}

export class AssertionError extends Error {
  constructor(options) {
    checkObject(options, 'options');
    const { message, operator, details, diff = 'simple' } = options;
    let { actual, expected } = options;
    if (message == null) {
      colors = palette(hasColors(process.stderr));
      if (actual instanceof Error && expected instanceof Error) {
        actual = copyError(actual);
        expected = copyError(expected);
      }
    }
    super(messageOf({ actual, expected, message, operator, isFull: diff === 'full' }));
    this.generatedMessage = !message;
    const hidden = (value) => ({ value, writable: true, configurable: true });
    Object.defineProperty(this, 'name', hidden('AssertionError'));
    Object.defineProperty(this, 'stack', hidden(`AssertionError [ERR_ASSERTION]: ${this.message}`));
    this.code = 'ERR_ASSERTION';
    const own = details ? {} : { actual, expected, operator };
    this.actual = own.actual;
    this.expected = own.expected;
    this.operator = own.operator;
    details?.forEach((detail, index) => {
      this[`message ${index}`] = detail.message;
      this[`actual ${index}`] = detail.actual;
      this[`expected ${index}`] = detail.expected;
      this[`operator ${index}`] = detail.operator;
      this[`stack trace ${index}`] = detail.stack;
    });
    this.diff = diff;
  }

  toString() {
    return `${this.name} [${this.code}]: ${this.message}`;
  }

  [inspect.custom](_, options) {
    const { actual, expected } = this;
    this.actual = cut(actual);
    this.expected = cut(expected);
    const shown = inspect(this, { ...options, customInspect: false, depth: 0 });
    this.actual = actual;
    this.expected = expected;
    return shown;
  }
}
