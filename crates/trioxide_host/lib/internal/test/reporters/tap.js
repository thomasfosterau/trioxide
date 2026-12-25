// The reporter for the Test Anything Protocol.

import { FROM_PROGRAM } from 'internal/test/failure';
import { types } from 'internal/util/types';
import { inspect } from 'util';

const LINE_BREAK = /\n|\r\n/;
const indent = (nesting) => '    '.repeat(nesting);
const show = (value) => inspect(value, { colors: false, breakLength: Infinity });
const isError = (value) => types.isNativeError(value) || value instanceof Error;

const ESCAPES = [
  ['\b', '\\b'],
  ['\f', '\\f'],
  ['\t', '\\t'],
  ['\n', '\\n'],
  ['\r', '\\r'],
  ['\v', '\\v'],
  // Node escapes the backslashes of the others too.
  ['\\', '\\\\'],
  ['#', '\\#'],
];

const escape = (text) => ESCAPES.reduce((result, [from, to]) => result.replaceAll(from, () => to), text);

const directive = (name, reason) =>
  ` # ${name}${typeof reason === 'string' && reason.length > 0 ? ` ${escape(reason)}` : ''}`;

function describeTest(status, { nesting, testNumber, name, skip, todo }) {
  let line = `${indent(nesting)}${status} ${testNumber}`;
  if (name) line += ` ${escape(`- ${name}`)}`;
  if (skip !== undefined) line += directive('SKIP', skip);
  else if (todo !== undefined) line += directive('TODO', todo);
  return `${line}\n`;
}

function describeDetails({ nesting, details = {}, file, line, column }, isFailure) {
  const own = indent(nesting);
  let text = `${own}  ---\n`;
  text += toYaml(own, 'duration_ms', details.duration_ms);
  text += toYaml(own, 'type', details.type);
  if (isFailure && file) text += toYaml(own, 'location', `${file}:${line}:${column}`);
  text += toYaml(own, null, details.error, new Set());
  return `${text}${own}  ...\n`;
}

const isAssertionLike = (value) => value && typeof value === 'object' && 'expected' in value && 'actual' in value;

function errorToYaml(own, value, seen) {
  const { cause, code, failureType } = value;
  let error = {
    message: value.message ?? '<unknown error>',
    name: value.name,
    stack: value.stack,
    code,
    expected: value.expected,
    actual: value.actual,
    operator: value.operator,
  };
  let isAssertion = isAssertionLike(value);
  if (code === 'ERR_TEST_FAILURE' && FROM_PROGRAM.has(failureType)) {
    error = {
      ...error,
      message: cause?.message ?? error.message,
      name: cause?.name ?? error.name,
      stack: cause?.stack ?? error.stack,
      code: cause?.code ?? code,
    };
    if (isAssertionLike(cause)) {
      error.expected = cause.expected;
      error.actual = cause.actual;
      error.operator = cause.operator ?? error.operator;
      isAssertion = true;
    }
  }
  let text = toYaml(own, 'error', error.message, seen);
  if (error.code) text += toYaml(own, 'code', error.code, seen);
  if (error.name && error.name !== 'Error') text += toYaml(own, 'name', error.name, seen);
  if (isAssertion) {
    text += toYaml(own, 'expected', error.expected, new Set(seen));
    text += toYaml(own, 'actual', error.actual, new Set(seen));
    if (error.operator) text += toYaml(own, 'operator', error.operator, seen);
  }
  if (typeof error.stack === 'string') {
    const lines = error.stack.split(LINE_BREAK).filter((line) => line.startsWith('    at '));
    const frames = lines.map((line) => line.slice(7)).filter((frame) => frame.length > 0);
    if (frames.length > 0) text += `${own}  stack: |-\n${frames.map((frame) => `${own}    ${frame}\n`).join('')}`;
  }
  return text;
}

function toYaml(own, name, value, seen) {
  if (value === undefined) return '';
  const prefix = `${own}  ${name}:`;
  if (value === null) return `${prefix} ~\n`;
  if (typeof value !== 'object') {
    const lines = typeof value === 'string' ? value.split(LINE_BREAK) : [];
    if (lines.length < 2) return `${prefix} ${show(value)}\n`;
    return `${prefix} |-\n${lines.map((line) => `${own}    ${line}\n`).join('')}`;
  }
  seen.add(value);
  const entries = Object.entries(value);
  const hasError = isError(value);
  let inner = own;
  let text = '';
  if (name != null) {
    text += prefix;
    if (types.isDate(value)) text += ` ${Date.prototype.toISOString.call(value)}`;
    text += '\n';
    inner += '  ';
  }
  for (const [key, member] of entries) {
    if (hasError && (key === 'cause' || key === 'code')) continue;
    text += seen.has(member) ? `${inner}  ${key}: <Circular>\n` : toYaml(inner, key, member, seen);
  }
  return hasError ? text + errorToYaml(own, value, seen) : text;
}

export async function* tap(source) {
  yield 'TAP version 13\n';
  for await (const { type, data } of source) {
    switch (type) {
      case 'test:fail':
        yield describeTest('not ok', data);
        yield describeDetails(data, true);
        break;
      case 'test:pass':
        yield describeTest('ok', data);
        yield describeDetails(data, false);
        break;
      case 'test:plan':
        yield `${indent(data.nesting)}1..${data.count}\n`;
        break;
      case 'test:start':
        yield `${indent(data.nesting)}# Subtest: ${escape(data.name)}\n`;
        break;
      case 'test:stderr':
      case 'test:stdout':
        for (const line of data.message.split(LINE_BREAK)) if (line.length > 0) yield `# ${escape(line)}\n`;
        break;
      case 'test:diagnostic':
        yield `${indent(data.nesting)}# ${escape(data.message)}\n`;
        break;
      default:
    }
  }
}
