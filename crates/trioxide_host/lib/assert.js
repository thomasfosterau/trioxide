// node:assert.

import { AssertionError } from 'internal/assert/error';
import { checkFunction, codedError, invalidArgumentType, invalidArgumentValue, received } from 'internal/errors';
import { provided } from 'internal/optional';
import { isDeepEqual, isDeepStrictEqual, isPartialStrictEqual } from 'internal/util/comparisons';
import { types } from 'internal/util/types';
import { inspect } from 'util';

const NOTHING = Symbol('nothing was thrown');
const OPTIONS = Symbol('options');

const isError = (value) => types.isNativeError(value) || value instanceof Error;
const diffOf = (self) => self?.[OPTIONS]?.diff;

function fails(options, isGenerated) {
  if (options.message instanceof Error) throw options.message;
  const error = new AssertionError(options);
  if (isGenerated !== undefined) error.generatedMessage = isGenerated;
  throw error;
}

function checkCount(values) {
  if (values.length < 2) {
    throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "actual" and "expected" arguments must be specified');
  }
}

/** Node also quotes the expression, which a compiled program doesn't have. */
function checkTruth(values) {
  const [value, message] = values;
  if (value) return;
  if (values.length === 0) {
    fails(
      { actual: value, expected: true, message: 'No value argument passed to `assert.ok()`', operator: '==' },
      true,
    );
  }
  if (isError(message)) throw message;
  fails({ actual: value, expected: true, message, operator: '==' }, message == null);
}

/** An assertion that compares two values. */
function comparison(name, operator, holds) {
  const assertion = {
    [name](...values) {
      checkCount(values);
      const [actual, expected, message] = values;
      if (!holds(actual, expected)) fails({ actual, expected, message, operator, diff: diffOf(this) });
    },
  }[name];
  Object.defineProperty(assertion, 'length', { value: 3, configurable: true });
  return assertion;
}

const areLooselyEqual = (a, b) => a == b || (Number.isNaN(a) && Number.isNaN(b));

/** What an error is compared by, in the message. */
class Comparison {
  constructor(source, keys, actual) {
    for (const key of keys) {
      if (!(key in source)) continue;
      const matches =
        typeof actual?.[key] === 'string' && types.isRegExp(source[key]) && source[key].exec(actual[key]) !== null;
      this[key] = matches ? actual[key] : source[key];
    }
  }
}

function checkErrorProperties(self, actual, expected, message, operator) {
  const keys = Object.keys(expected);
  if (expected instanceof Error) keys.push('name', 'message');
  else if (keys.length === 0) throw invalidArgumentValue('error', expected, 'may not be an empty object');
  for (const key of keys) {
    const isMatch =
      typeof actual[key] === 'string' && types.isRegExp(expected[key]) && expected[key].exec(actual[key]) !== null;
    if (isMatch || (key in actual && isDeepStrictEqual(actual[key], expected[key]))) continue;
    if (message) fails({ actual, expected, message, operator, diff: diffOf(self) });
    const error = new AssertionError({
      actual: new Comparison(actual, keys),
      expected: new Comparison(expected, keys, actual),
      operator: 'deepStrictEqual',
      diff: diffOf(self),
    });
    throw Object.assign(error, { actual, expected, operator });
  }
}

/** Why an error isn't the expected one, or nothing if it is. */
function describeMismatch(actual, expected) {
  if (types.isRegExp(expected)) {
    const text = String(actual);
    if (expected.exec(text) !== null) return undefined;
    return `The input did not match the regular expression ${inspect(expected)}. Input:\n\n${inspect(text)}\n`;
  }
  if (expected.prototype !== undefined && actual instanceof expected) return undefined;
  if (Object.prototype.isPrototypeOf.call(Error, expected)) {
    const start = `The error is expected to be an instance of "${expected.name}". Received `;
    if (!isError(actual)) return `${start}"${inspect(actual, { depth: -1 })}"`;
    const name = actual.constructor?.name || actual.name;
    const isNamesake = expected.name === name;
    const own = isNamesake ? 'an error with identical name but a different prototype.' : `"${name}"`;
    return `${start}${own}${actual.message ? `\n\nError message:\n\n${actual.message}` : ''}`;
  }
  const result = Reflect.apply(expected, {}, [actual]);
  if (result === true) return undefined;
  const name = expected.name ? `"${expected.name}" ` : '';
  const caught = isError(actual) ? `\n\nCaught error:\n\n${actual}` : '';
  return `The ${name}validation function is expected to return "true". Received ${inspect(result)}${caught}`;
}

function checkError(self, actual, expected, message, operator) {
  if (typeof expected !== 'function' && !types.isRegExp(expected)) {
    if (typeof actual === 'object' && actual !== null) {
      checkErrorProperties(self, actual, expected, message, operator);
      return;
    }
    const error = new AssertionError({
      actual,
      expected,
      message,
      operator: 'deepStrictEqual',
      diff: diffOf(self),
    });
    throw Object.assign(error, { operator });
  }
  const mismatch = describeMismatch(actual, expected);
  if (mismatch === undefined) return;
  const error = new AssertionError({
    actual,
    expected,
    message: message || mismatch,
    operator,
    diff: diffOf(self),
  });
  error.generatedMessage = !message;
  throw error;
}

function thrownBy(run) {
  checkFunction(run, 'fn');
  try {
    run();
  } catch (error) {
    return error;
  }
  return NOTHING;
}

const isPromise = (value) =>
  types.isPromise(value) ||
  (value !== null &&
    typeof value === 'object' &&
    typeof value.then === 'function' &&
    typeof value.catch === 'function');

async function rejectionOf(source) {
  let promise = source;
  if (typeof source === 'function') {
    promise = source();
    if (!isPromise(promise)) {
      throw codedError(
        TypeError,
        'ERR_INVALID_RETURN_VALUE',
        `Expected instance of Promise to be returned from the "promiseFn" function but got${received(promise).slice(9)}.`,
      );
    }
  } else if (!isPromise(source)) {
    throw invalidArgumentType('promiseFn', 'of type function or an instance of Promise', source);
  }
  try {
    await promise;
  } catch (error) {
    return error;
  }
  return NOTHING;
}

function ambiguous(message) {
  return codedError(TypeError, 'ERR_AMBIGUOUS_ARGUMENT', `The "error/message" argument is ambiguous. ${message}`);
}

function expectError(self, operator, actual, values) {
  let [expected, message] = values;
  const invalid = () =>
    invalidArgumentType('error', 'of type function or an instance of Error, RegExp, or Object', expected);
  if (typeof expected === 'string') {
    if (values.length === 2) throw invalid();
    if (typeof actual === 'object' && actual !== null) {
      if (actual.message === expected) {
        throw ambiguous(`The error message "${actual.message}" is identical to the message.`);
      }
    } else if (actual === expected) {
      throw ambiguous(`The error "${actual}" is identical to the message.`);
    }
    message = expected;
    expected = undefined;
  } else if (expected != null && typeof expected !== 'object' && typeof expected !== 'function') {
    throw invalid();
  }
  if (actual === NOTHING) {
    const kind = operator === 'rejects' ? 'rejection' : 'exception';
    const name = expected?.name ? ` (${expected.name})` : '';
    fails({
      actual: undefined,
      expected,
      operator,
      message: `Missing expected ${kind}${name}${message ? `: ${message}` : '.'}`,
      diff: diffOf(self),
    });
  }
  if (expected) checkError(self, actual, expected, message, operator);
}

function expectNoError(self, operator, actual, [first, second]) {
  if (actual === NOTHING) return;
  const isMessage = typeof first === 'string';
  const expected = isMessage ? undefined : first;
  const message = isMessage ? first : second;
  if (expected && typeof expected !== 'function' && !types.isRegExp(expected)) {
    throw invalidArgumentType('expected', 'of type function or an instance of RegExp', expected);
  }
  const isError = expected && Object.prototype.isPrototypeOf.call(Error, expected);
  const isUnwanted =
    !expected ||
    (isError ? actual instanceof expected : describeMismatch(actual, expected) === undefined);
  if (!isUnwanted) throw actual;
  const kind = operator === 'doesNotReject' ? 'rejection' : 'exception';
  fails({
    actual,
    expected,
    operator,
    message: `Got unwanted ${kind}${message ? `: ${message}` : '.'}\nActual message: "${actual?.message}"`,
    diff: diffOf(self),
  });
}

function checkMatch(self, operator, text, pattern, message) {
  if (!types.isRegExp(pattern)) throw invalidArgumentType('regexp', 'an instance of RegExp', pattern);
  const isExpected = operator === 'match';
  if (typeof text === 'string' && (pattern.exec(text) !== null) === isExpected) return;
  if (message instanceof Error) throw message;
  let own;
  if (typeof text !== 'string') {
    own = `The "string" argument must be of type string. Received type ${typeof text} (${inspect(text)})`;
  } else {
    const start = isExpected ? 'The input did not match' : 'The input was expected to not match';
    own = `${start} the regular expression ${inspect(pattern)}. Input:\n\n${inspect(text)}\n`;
  }
  fails({ actual: text, expected: pattern, message: message || own, operator, diff: diffOf(self) }, !message);
}

let hasWarned = false;

const assertions = {
  fail(...values) {
    const [actual, expected, message, operator] = values;
    if (values.length <= 1) {
      if (actual instanceof Error) throw actual;
      const isGenerated = actual == null;
      const own = { message: isGenerated ? 'Failed' : actual, operator: 'fail', diff: diffOf(this) };
      fails({ actual: isGenerated ? actual : undefined, expected: undefined, ...own }, isGenerated || !actual);
    }
    if (!hasWarned) {
      hasWarned = true;
      process.stderr.write(
        `(node:${process.pid}) [DEP0094] DeprecationWarning: assert.fail() with more than one argument is ` +
          'deprecated. Please use assert.strictEqual() instead or only pass a message.\n',
      );
    }
    const shown = values.length === 2 ? '!=' : (operator ?? 'fail');
    fails({ actual, expected, message, operator: shown, diff: diffOf(this) });
  },
  equal: comparison('equal', '==', areLooselyEqual),
  notEqual: comparison('notEqual', '!=', (a, b) => !areLooselyEqual(a, b)),
  deepEqual: comparison('deepEqual', 'deepEqual', isDeepEqual),
  notDeepEqual: comparison('notDeepEqual', 'notDeepEqual', (a, b) => !isDeepEqual(a, b)),
  deepStrictEqual: comparison('deepStrictEqual', 'deepStrictEqual', isDeepStrictEqual),
  notDeepStrictEqual: comparison(
    'notDeepStrictEqual',
    'notDeepStrictEqual',
    (a, b) => !isDeepStrictEqual(a, b),
  ),
  strictEqual: comparison('strictEqual', 'strictEqual', Object.is),
  notStrictEqual: comparison('notStrictEqual', 'notStrictEqual', (a, b) => !Object.is(a, b)),
  partialDeepStrictEqual: comparison('partialDeepStrictEqual', 'partialDeepStrictEqual', isPartialStrictEqual),
  match(text, pattern, message) {
    checkMatch(this, 'match', text, pattern, message);
  },
  doesNotMatch(text, pattern, message) {
    checkMatch(this, 'doesNotMatch', text, pattern, message);
  },
  throws(run, ...values) {
    expectError(this, 'throws', thrownBy(run), values);
  },
  async rejects(source, ...values) {
    expectError(this, 'rejects', await rejectionOf(source), values);
  },
  doesNotThrow(run, ...values) {
    expectNoError(this, 'doesNotThrow', thrownBy(run), values);
  },
  async doesNotReject(source, ...values) {
    expectNoError(this, 'doesNotReject', await rejectionOf(source), values);
  },
  ifError(error) {
    if (error === null || error === undefined) return;
    let shown;
    if (typeof error === 'object' && typeof error.message === 'string') {
      shown = error.message.length === 0 && error.constructor ? error.constructor.name : error.message;
    } else {
      shown = inspect(error);
    }
    fails(
      {
        actual: error,
        expected: null,
        operator: 'ifError',
        message: `ifError got unwanted exception: ${shown}`,
        diff: diffOf(this),
      },
      false,
    );
  },
};

const strictly = {
  equal: assertions.strictEqual,
  deepEqual: assertions.deepStrictEqual,
  notEqual: assertions.notStrictEqual,
  notDeepEqual: assertions.notDeepStrictEqual,
};

/** An own set of assertions, with options. */
export function Assert(options) {
  if (!new.target) {
    throw codedError(TypeError, 'ERR_CONSTRUCT_CALL_REQUIRED', "Class constructor Assert cannot be invoked without `new`");
  }
  const own = { strict: true, ...options };
  if (own.diff !== undefined && !['simple', 'full'].includes(own.diff)) {
    throw invalidArgumentValue('options.diff', own.diff, "must be one of: 'simple', 'full'");
  }
  this.AssertionError = AssertionError;
  Object.defineProperty(this, OPTIONS, { value: own });
  if (own.strict) Object.assign(this, strictly);
}
Object.assign(Assert.prototype, assertions, {
  ok(...values) {
    checkTruth(values);
  },
});

function assert(...values) {
  checkTruth(values);
}
Object.defineProperty(assert, 'name', { value: 'ok', configurable: true });

export function strict(...values) {
  checkTruth(values);
}

Object.assign(assert, { AssertionError, ok: assert }, assertions);
/** It's only there if the program names it. */
export const CallTracker = provided('assert/calls');
if (CallTracker !== undefined) assert.CallTracker = CallTracker;
assert.strict = Object.assign(strict, assert, strictly, { Assert });
strict.strict = strict;
assert.Assert = Assert;

export const {
  deepEqual,
  deepStrictEqual,
  doesNotMatch,
  doesNotReject,
  doesNotThrow,
  equal,
  fail,
  ifError,
  match,
  notDeepEqual,
  notDeepStrictEqual,
  notEqual,
  notStrictEqual,
  partialDeepStrictEqual,
  rejects,
  strictEqual,
  throws,
} = assertions;
export { AssertionError, assert as ok };
export default assert;
