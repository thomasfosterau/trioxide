// Small BigInts are stored unlike large ones, which nothing here may show.

/** Integers around the ends of each form, and of 64 bits. */
function samples(): bigint[] {
  const all: bigint[] = [0n];
  for (const power of [0n, 1n, 31n, 53n, 61n, 62n, 63n, 64n, 100n]) {
    for (let offset = -1n; offset <= 1n; offset++) all.push(2n ** power + offset, -(2n ** power) + offset);
  }
  return all;
}

/** What a function gives, or the error it throws. */
function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return String(error);
  }
}

/** A short text that depends on all of `text`. */
function digest(text: string): string {
  let hash = 7;
  for (let i = 0; i < text.length; i++) hash = (Math.imul(hash, 31) + text.charCodeAt(i)) | 0;
  return `${text.length} ${hash}`;
}

function binary(name: string, operator: (x: bigint, y: bigint) => unknown): void {
  const all = samples();
  let text = '';
  for (const x of all) for (const y of all) text += `${attempt(() => operator(x, y))},`;
  console.log(name, digest(text), text.slice(-60));
}

function unary(name: string, operator: (x: bigint) => unknown): void {
  console.log(name, samples().map((x) => attempt(() => operator(x))).join(' '));
}

export function main(): void {
  binary('+', (x, y) => x + y);
  binary('-', (x, y) => x - y);
  binary('*', (x, y) => x * y);
  binary('/', (x, y) => x / y);
  binary('%', (x, y) => x % y);
  binary('&', (x, y) => x & y);
  binary('|', (x, y) => x | y);
  binary('^', (x, y) => x ^ y);
  binary('<', (x, y) => x < y);
  binary('>=', (x, y) => x >= y);
  binary('===', (x, y) => x === y);
  binary('**', (x, y) => (y < 0n || y > 70n ? 0n : x ** y));
  binary('<<', (x, y) => (y > 200n ? 0n : x << y));
  binary('>>', (x, y) => (y < -200n ? 0n : x >> y));
  binary('Number <', (x, y) => Number(x) < y);
  binary('== Number', (x, y) => (x as unknown) == Number(y));
  unary('-x', (x) => -x);
  unary('~x', (x) => ~x);
  unary('++x', (x) => ++x);
  unary('x--', (x) => [x--, x]);
  unary('Number', (x) => Number(x));
  unary('BigInt(Number)', (x) => BigInt(Number(x)));
  unary('BigInt(String)', (x) => BigInt(String(x)));
  unary('toString', (x) => [x.toString(2), x.toString(16), x.toString(36)]);
  unary('!x', (x) => !x);
  for (const bits of [0, 1, 8, 62, 63, 64, 65, 128]) {
    unary(`asIntN ${bits}`, (x) => BigInt.asIntN(bits, x));
    unary(`asUintN ${bits}`, (x) => BigInt.asUintN(bits, x));
  }

  // Distances that are too far for any integer.
  const far = 10n ** 30n;
  for (const x of [0n, 5n, -5n, 1n << 70n, -(1n << 70n)]) {
    console.log(attempt(() => x >> far), attempt(() => x << -far));
    if (x === 0n) console.log(x << far, x >> -far);
    else console.log(attempt(() => x << far), attempt(() => x >> -far));
  }

  // The same integer however it was made is the same key.
  const large = 1n << 63n;
  const keys = new Map<bigint, string>([[5n, 'five'], [large, 'large']]);
  console.log(keys.get((large + 5n) % large), keys.get(large * 2n - large), keys.get(6n));
  console.log(new Set([large - large, 0n, -0n]).size, Object.is(large - large, 0n));

  const signed = new BigInt64Array([large, large - 1n, -1n, -large]);
  const unsigned = new BigUint64Array(signed.buffer);
  console.log(signed, unsigned, signed.includes(-large), unsigned.indexOf(large));
  console.log([1n, large, [-large]], { small: 1n, large }, Object(large), structuredClone([3n, large]));
  console.log(attempt(() => JSON.stringify({ small: 1n })), attempt(() => JSON.stringify([large])));
  for (const value of [1.5, NaN, 1e300, -(2 ** 62), 2 ** 63, 9e18, 2 ** 70 + 2 ** 20, '0x1f', ' -12 ', '1.0', '', true, null]) {
    console.log(attempt(() => BigInt(value as string)));
  }
}
