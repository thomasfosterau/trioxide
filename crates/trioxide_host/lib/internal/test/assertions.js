// The assertions of `t.assert`.

import assert from 'assert';
import { checkFunction, checkString } from 'internal/errors';

const NAMES = [
  'deepEqual',
  'deepStrictEqual',
  'doesNotMatch',
  'doesNotReject',
  'doesNotThrow',
  'equal',
  'fail',
  'ifError',
  'match',
  'notDeepEqual',
  'notDeepStrictEqual',
  'notEqual',
  'notStrictEqual',
  'partialDeepStrictEqual',
  'rejects',
  'strictEqual',
  'throws',
];

const map = new Map(NAMES.map((name) => [name, assert[name]]));

export const assertions = {
  map,
  register(name, fn) {
    checkString(name, 'name');
    checkFunction(fn, 'fn');
    map.set(name, fn);
  },
};
