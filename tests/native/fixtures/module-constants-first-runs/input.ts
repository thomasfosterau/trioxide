// @ts-nocheck
// Constants of modules that functions read which are declared before them: whether anything reads
// them too early decides whether they need a check, or can be `undefined`.
import { early, late } from './getter.js';
import { Amount, LOWEST, from, names } from './late.js';
import { before, after } from './plain.js';
import { both } from './round.js';
import { log, now } from './soon.js';

export function main() {
  let sum = Amount.ZERO;
  for (let index = -200; index < 200; index++) sum = sum.plus(from(index)).negate();
  console.log(sum.value, sum.isZero(), Amount.ZERO.isZero(), Amount.ONE.value, names);
  console.log(from(-128).negate() === LOWEST, from(0) === Amount.ZERO);
  console.log(log.join('\n'));
  console.log(now());
  console.log(before.join());
  console.log(after());
  console.log(both(), early, late());
}
