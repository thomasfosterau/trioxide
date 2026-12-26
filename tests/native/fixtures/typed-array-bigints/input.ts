// Elements of BigInt64Array and BigUint64Array, which are read and written as integers.

const signed = new BigInt64Array(6);
const unsigned = new BigUint64Array(6);

/** Elements keep the lowest 64 bits, while an assignment's value is all of what was assigned. */
function wrapping(): void {
  const big = 2n ** 70n + 5n;
  console.log((signed[0] = big), signed[0], (unsigned[0] = -big), unsigned[0]);
  signed[1] = 9223372036854775807n;
  unsigned[1] = 18446744073709551615n;
  console.log((signed[1] += 1n), signed[1], (unsigned[1] += 2n), unsigned[1]);
  console.log((signed[1] -= 1n), signed[1], (unsigned[1] -= 3n), unsigned[1]);
  console.log((signed[1] *= signed[1]!), signed[1], (unsigned[1] *= unsigned[1]!), unsigned[1]);
  signed[2] = 9223372036854775807n;
  unsigned[2] = 0n;
  console.log(signed[2]++, signed[2], --unsigned[2], unsigned[2], unsigned[2]++, unsigned[2]);
  unsigned[3] = 1n;
  unsigned[3] <<= 63n;
  console.log(unsigned[3], (unsigned[3] <<= 1n), unsigned[3]);
  signed[3] = -9n;
  signed[3] >>= 1n;
  console.log(signed[3], (signed[3] /= 2n), (signed[3] %= 2n), (signed[3] **= 3n), signed[3]);
}

/** Remainders and quotients of what is and isn't negative. */
function dividing(): void {
  signed.set([-7n, 7n, -9223372036854775808n, 9223372036854775807n, 0n, -1n]);
  unsigned.set([7n, 18446744073709551615n, 9223372036854775808n, 1n, 0n, 1000003n]);
  let quotients = 0n;
  let rests = 0n;
  for (let i = 0; i < 6; i++) {
    quotients = BigInt.asIntN(64, quotients * 3n + signed[i]! / 5n + unsigned[i]! / 5n);
    rests = BigInt.asIntN(64, rests * 3n + (signed[i]! % 5n) + (unsigned[i]! % 5n));
  }
  console.log(quotients, rests, signed[2]! / -1n, signed[2]! % -1n);
  try {
    console.log(signed[0]! / signed[4]!);
  } catch (error) {
    console.log((error as Error).name);
  }
}

/** What isn't in the array is `undefined`, and writes to there are only evaluated. */
function outside(at: number): void {
  const found: bigint | undefined = signed[at];
  console.log(found, found === undefined, signed[at] ?? -1n, typeof unsigned[at], signed[-1]);
  console.log((signed[at] = 5n), signed[at], signed.length, signed[0.5], signed[NaN]);
  try {
    signed[at]! += 1n;
  } catch (error) {
    console.log((error as Error).name);
  }
}

/** Numbers and BigInts don't mix, but compare. */
function mixing(numbers: Float64Array): void {
  signed[0] = 3n;
  for (const wrong of [3, null, undefined, '4', '4.5', true] as unknown as bigint[]) {
    try {
      signed[0] = wrong;
      console.log(signed[0]);
    } catch (error) {
      console.log((error as Error).name);
    }
  }
  numbers[0] = 1.5;
  console.log(signed[0]! < numbers[0]!, signed[0]! > numbers[0]!, signed[0]! === 1n);
  console.log(Number(signed[0]) + numbers[0]!, Number(unsigned[1]!), BigInt(numbers.length) + signed[0]!);
}

const rotated = (x: bigint, by: bigint): bigint =>
  BigInt.asUintN(64, x << by) | (x >> (64n - by));

/** xoshiro256**, whose state is in an array. */
function random(state: BigUint64Array): bigint {
  const result = BigInt.asUintN(64, rotated(BigInt.asUintN(64, state[1]! * 5n), 7n) * 9n);
  const shifted = BigInt.asUintN(64, state[1]! << 17n);
  state[2] ^= state[0]!;
  state[3] ^= state[1]!;
  state[1] ^= state[2]!;
  state[0] ^= state[3]!;
  state[2] ^= shifted;
  state[3] = rotated(state[3]!, 45n);
  return result;
}

class Matrix {
  readonly cells: BigInt64Array;
  constructor(readonly size: number) {
    this.cells = new BigInt64Array(size * size);
  }
  /** Modulo a prime, as counting paths does. */
  times(other: Matrix): Matrix {
    const result = new Matrix(this.size);
    for (let i = 0; i < this.size; i++) {
      for (let j = 0; j < this.size; j++) {
        let sum = 0n;
        for (let k = 0; k < this.size; k++) {
          sum = (sum + this.cells[i * this.size + k]! * other.cells[k * this.size + j]!) % 1000000007n;
        }
        result.cells[i * this.size + j] = sum;
      }
    }
    return result;
  }
}

/** Buffers that change under a loop. */
function buffers(): void {
  const buffer = new ArrayBuffer(32, { maxByteLength: 64 });
  const view = new BigInt64Array(buffer);
  const words = new Uint32Array(buffer);
  words[1] = 1;
  words[2] = 4294967295;
  words[3] = 4294967295;
  console.log(view, view[0], view[1]);
  let seen = '';
  for (let i = 0; i < 6; i++) {
    if (i === 2) buffer.resize(40);
    if (i === 4) buffer.resize(24);
    seen += `${view[i]} `;
  }
  console.log(seen, view.length);
  const moved = buffer.transfer();
  view[0] = 4n;
  console.log(view[0], view.length, new BigInt64Array(moved)[1]);
  const shared = new BigUint64Array(new SharedArrayBuffer(16));
  Atomics.add(shared, 1, 5n);
  shared[1]!--;
  console.log(shared[1], Atomics.load(shared, 1));
}

/** Elements as conditions, in comparisons and calls. */
function uses(values: BigInt64Array): string {
  let positive = 0;
  let largest = values[0]!;
  for (let i = 0; i < values.length; i++) {
    if (values[i]! > 0n) positive++;
    if (values[i]! > largest) largest = values[i]!;
    if (!values[i]) positive += 100;
  }
  let last: bigint | undefined;
  for (const value of values) last = value;
  return `${positive} ${largest} ${last} ${values.at(-1)} ${-values[0]!} ${~values[1]!} ${values.indexOf(4n)}`;
}

class Counters extends BigUint64Array {
  bump(at: number): bigint {
    return ++this[at]!;
  }
}

/** Elements that are compared right after they are changed. */
function compared(count: number): void {
  const signed = new BigInt64Array([5n, -1n]);
  const unsigned = new BigUint64Array([1n, 7n]);
  let large = 2n ** 64n - 2n;
  let isOther = false;
  const seen: boolean[] = [];
  for (let i = 0; i < count; i++) {
    const other = signed.length - 1;
    isOther = (unsigned[other]! += signed[other]!) !== (isOther ? signed[i]! : large);
    seen.push(isOther);
    large = BigInt.asIntN(64, unsigned[i % 2]!) + BigInt(i);
  }
  console.log(seen, unsigned, large);
}

export function main(): void {
  compared(3);
  wrapping();
  dividing();
  outside(6);
  outside(100);
  mixing(new Float64Array(2));
  const state = BigUint64Array.of(1n, 2n, 3n, 4n);
  let sum = 0n;
  for (let i = 0; i < 1000; i++) sum = BigInt.asUintN(64, sum + random(state));
  console.log(sum, state);
  let paths = new Matrix(3);
  paths.cells.set([1n, 1n, 0n, 1n, 0n, 1n, 0n, 1n, 1n]);
  for (let i = 0; i < 40; i++) paths = paths.times(paths);
  console.log(paths.cells.join());
  buffers();
  console.log(uses(BigInt64Array.of(-5n, 4n, 0n, 9n, -2n)), uses(new BigInt64Array(2)));
  const counters = new Counters(2);
  counters.fill(18446744073709551614n);
  console.log(counters.bump(1), counters.bump(1), counters.bump(0));
}
