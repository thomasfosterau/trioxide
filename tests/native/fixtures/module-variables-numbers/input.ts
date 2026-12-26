// Variables of a module that hold Numbers, Booleans and BigInts, and that functions change.
import { bump, shared } from './counts.js';

let state = 42n;
let masked = 0n;
let growing = 1n;
let small = 0;
let real = 0.5;
let isOdd = false;
let last: number | undefined;
let lastBig: bigint | undefined = 3n;
let mode: 'on' | 'off' = 'off';
let changed: number | string = 1;
const computed = Math.floor(real * 9);
var hoisted = 7;
var early: number;

function next(): bigint {
  state = BigInt.asUintN(64, state * 6364136223846793005n + 1442695040888963407n);
  return state >> 33n;
}

function count(times: number): bigint {
  for (let i = 0; i < times; i++) masked = (masked + 3n) & 0xffn;
  return masked;
}

/** Counters that masks, remainders and `BigInt.asUintN` bound, however slowly they grow. */
function bounded(times: number): string {
  let byMask = 0n;
  let byRest = 5n;
  let byBits = 0n;
  let below = 0n;
  let doubled = 1n;
  for (let i = 0; i < times; i++) {
    byMask = (byMask + 1n) & 0xffffffffn;
    byRest = (byRest * 7n + 1n) % 1000000007n;
    byBits = BigInt.asUintN(32, byBits + 1000000007n);
    below = BigInt.asIntN(64, below - 4611686018427387904n);
    doubled = (doubled << 1n) % 0xffffffffffffffc5n;
  }
  return `${byMask} ${byRest} ${byBits} ${below} ${doubled}`;
}

function change(by: number): number {
  small += by;
  small++;
  real *= 1.5;
  isOdd = !isOdd;
  last = last === undefined ? by : undefined;
  lastBig = lastBig === undefined ? state & 7n : undefined;
  mode = mode === 'on' ? 'off' : 'on';
  changed = isOdd ? `${changed}` : small;
  growing *= 1000003n;
  hoisted -= 2;
  early = by;
  return small-- + --hoisted + computed;
}

/** Uses variables before they are initialised. */
function tooEarly(): string {
  try {
    return `${late} ${lateBig}`;
  } catch (error) {
    return (error as Error).message;
  }
}
const before = [tooEarly(), early!, typeof hoisted];
let late = 1;
let lateBig = 2n;

export function main(): void {
  console.log(before, tooEarly());
  let sum = 0n;
  for (let i = 0; i < 1000; i++) sum = (sum + next()) & 0xffffffffffffn;
  console.log(sum, state, count(1000), bounded(1000));
  const readers: (() => unknown)[] = [];
  for (let i = 0; i < 5; i++) {
    const result = change(i);
    readers.push(() => [small + i, growing, mode]);
    console.log(result, small, real, isOdd, last, lastBig, mode, changed, growing, hoisted, early);
  }
  console.log(readers.map((read) => read()));
  // The value from before what is on the right changes it.
  console.log(small + change(1) + small, masked + count(1) + masked, (small += change(2)), small);
  console.log([state, next(), state], masked++, ++masked, `${masked}${count(2)}${masked}`);
  console.log(bump(), shared, bump(), shared);
  late += 1;
  lateBig = -lateBig;
  console.log(tooEarly());
}
