// What node:util only has for old programs.

import { provide } from 'internal/optional';
import { deprecate } from 'internal/util/deprecate';
import { types } from 'internal/util/types';
import { format } from 'native:util';

const isBuffer = (value) => typeof Buffer === 'function' && Buffer.isBuffer(value);

/** The name, what to use instead, the code of the warning, and the function. */
const checks = [
  ['isArray', '`Array.isArray()`', 'DEP0044', Array.isArray],
  ['isBoolean', '`typeof arg === "boolean"`', 'DEP0045', (value) => typeof value === 'boolean'],
  ['isBuffer', '`Buffer.isBuffer()`', 'DEP0046', isBuffer],
  ['isDate', '`arg instanceof Date`', 'DEP0047', types.isDate],
  [
    'isError',
    '`ObjectPrototypeToString(e) === "[object Error]" || e instanceof Error`',
    'DEP0048',
    (value) => types.isNativeError(value) || value instanceof Error,
  ],
  ['isFunction', '`typeof arg === "function"`', 'DEP0049', (value) => typeof value === 'function'],
  ['isNull', '`arg === null`', 'DEP0050', (value) => value === null],
  ['isNullOrUndefined', '`arg === null || arg === undefined`', 'DEP0051', (value) => value == null],
  ['isNumber', '`typeof arg === "number"`', 'DEP0052', (value) => typeof value === 'number'],
  [
    'isObject',
    '`arg !== null && typeof arg === "object"`',
    'DEP0053',
    (value) => value !== null && typeof value === 'object',
  ],
  [
    'isPrimitive',
    '`arg === null || (typeof arg !== "object" && typeof arg !== "function")`',
    'DEP0054',
    (value) => value === null || (typeof value !== 'object' && typeof value !== 'function'),
  ],
  ['isRegExp', '`arg instanceof RegExp`', 'DEP0055', types.isRegExp],
  ['isString', '`typeof arg === "string"`', 'DEP0056', (value) => typeof value === 'string'],
  ['isSymbol', '`arg === "symbol"`', 'DEP0057', (value) => typeof value === 'symbol'],
  ['isUndefined', '`arg === undefined`', 'DEP0058', (value) => value === undefined],
];
// Node's messages, which differ in their spaces.
const SPACED = ['isBoolean', 'isString', 'isSymbol', 'isDate', 'isFunction'];

const legacy = {};
for (const [name, instead, code, check] of checks) {
  const space = SPACED.includes(name) ? '  ' : ' ';
  legacy[name] = deprecate(
    check,
    `The \`util.${name}\` API is deprecated.${space}Please use ${instead} instead.`,
    code,
  );
}

legacy._extend = deprecate(
  (target, source) => (source === null || typeof source !== 'object' ? target : Object.assign(target, source)),
  'The `util._extend` API is deprecated. Please use Object.assign() instead.',
  'DEP0060',
);

const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
legacy.log = deprecate(
  (...values) => {
    const now = new Date();
    const time = [now.getHours(), now.getMinutes(), now.getSeconds()];
    const shown = time.map((part) => `${part}`.padStart(2, '0')).join(':');
    console.log('%s - %s', `${now.getDate()} ${months[now.getMonth()]} ${shown}`, format(...values));
  },
  'The `util.log API is deprecated. Please use console.log() with a custom formatter or a third-party logger instead.',
  'DEP0059',
);

provide('legacy', legacy);
