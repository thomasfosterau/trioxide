// The shortest way from one list to another (Myers' algorithm), for `util.diff` and the messages
// of node:assert.

import { invalidArgumentType } from 'internal/errors';
import { provide } from 'internal/optional';

export const DELETE = -1;
export const KEEP = 0;
export const INSERT = 1;

/**
 * The steps that make `actual` of `expected`, from the last to the first: `[INSERT, item]` for
 * what only `actual` has and `[DELETE, item]` for what only `expected` has. Lines of an inspected
 * value may differ in a comma at the end.
 */
export function shortestEdit(actual, expected, ignoresCommas = false) {
  const areEqual = (a, b) => a === b || (ignoresCommas && (`${a},` === b || a === `${b},`));
  const most = actual.length + expected.length;
  // How far into `actual` each diagonal (`x - y`) reaches, after each number of edits.
  const reach = new Int32Array(2 * most + 3);
  const middle = most + 1;
  const history = [];
  const comesFromAbove = (own, diagonal, edits) =>
    diagonal === -edits ||
    (diagonal !== edits && own[middle + diagonal - 1] < own[middle + diagonal + 1]);

  let edits = 0;
  search: for (; edits <= most; edits += 1) {
    history.push(reach.slice(middle - edits - 1, middle + edits + 2));
    for (let diagonal = -edits; diagonal <= edits; diagonal += 2) {
      let x = comesFromAbove(reach, diagonal, edits)
        ? reach[middle + diagonal + 1]
        : reach[middle + diagonal - 1] + 1;
      while (
        x < actual.length &&
        x - diagonal < expected.length &&
        areEqual(actual[x], expected[x - diagonal])
      ) {
        x += 1;
      }
      reach[middle + diagonal] = x;
      if (x >= actual.length && x - diagonal >= expected.length) break search;
    }
  }

  const steps = [];
  let x = actual.length;
  let y = expected.length;
  for (; edits >= 0; edits -= 1) {
    const own = history[edits];
    const at = (diagonal) => own[diagonal + edits + 1];
    const diagonal = x - y;
    const isAbove =
      diagonal === -edits || (diagonal !== edits && at(diagonal - 1) < at(diagonal + 1));
    const previous = isAbove ? diagonal + 1 : diagonal - 1;
    const previousX = at(previous);
    const previousY = previousX - previous;
    while (x > previousX && y > previousY) {
      x -= 1;
      y -= 1;
      const isWithoutComma = ignoresCommas && !actual[x].endsWith(',');
      steps.push([KEEP, isWithoutComma ? expected[y] : actual[x]]);
    }
    if (edits === 0) break;
    if (x > previousX) {
      x -= 1;
      steps.push([INSERT, actual[x]]);
    } else {
      y -= 1;
      steps.push([DELETE, expected[y]]);
    }
  }
  return steps;
}

function listOf(value, name) {
  if (typeof value === 'string') return Array.from({ length: value.length }, (_, index) => value[index]);
  if (!Array.isArray(value)) throw invalidArgumentType(name, 'of type string', value);
  value.forEach((item, index) => {
    if (typeof item !== 'string') throw invalidArgumentType(`${name}[${index}]`, 'of type string', item);
  });
  return value;
}

/** `util.diff`. */
export function diff(actual, expected) {
  if (actual === expected) return [];
  return shortestEdit(listOf(actual, 'actual'), listOf(expected, 'expected')).reverse();
}

provide('diff', diff);
