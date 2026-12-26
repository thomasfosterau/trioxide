// BigInts and Numbers that Rust holds as integers: in a module's variables, in typed arrays, and
// where only a mask or `BigInt.asUintN` bounds what a loop makes of them.
let state = 1n;
let calls = 0;

function next(): bigint {
  calls++;
  state = BigInt.asUintN(64, state * 6364136223846793005n + 1442695040888963407n);
  return state >> 33n;
}

function sum(times: number): bigint {
  let total = 0n;
  for (let i = 0; i < times; i++) total = (total + next()) & 0xffffffffn;
  return total;
}

function fold(words: BigUint64Array): bigint {
  let folded = 0n;
  for (let i = 0; i < words.length; i++) {
    words[i] ^= folded;
    folded = words[i]! % 1000003n;
  }
  return folded;
}

function adler(data: Uint8Array): number {
  let a = 1;
  let b = 0;
  for (let i = 0; i < data.length; i++) {
    a = (a + data[i]!) % 65521;
    b = (b + a) % 65521;
  }
  return b * 65536 + a;
}

export function main(): void {
  console.log(sum(3), calls, fold(BigUint64Array.of(5n, 7n)), adler(Uint8Array.of(1, 2)));
}
