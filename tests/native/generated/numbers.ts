// Arrays of Numbers are lists of `f64`, and reading one gives a Number or `undefined`.
export function sieve(limit: number): number[] {
  const composite = [1, 1];
  const primes: number[] = [];
  while (composite.length <= limit) composite.push(0);
  for (let i = 2; i <= limit; i++) {
    if (composite[i]) continue;
    primes.push(i);
    for (let j = i * i; j <= limit; j += i) composite[j]++;
  }
  return primes;
}

function find(numbers: number[], wanted: number): number | undefined {
  for (const number of numbers) if (number >= wanted) return number;
  return undefined;
}

function first(rows: number[][]): number {
  return rows[0][0] ?? -1;
}

// Integers between bitwise operations are integers of Rust.
function mix(hash: number, word: number): number {
  const scrambled = Math.imul((word << 15) | (word >>> 17), 0x1b873593);
  return Math.imul(~(hash ^ scrambled) >>> 0, 5) | 0;
}

// That is called without looking `Math` up.
function roll(sides: number): number {
  return Math.floor(Math.random() * sides);
}

const primes = sieve(50);
const found = find(primes, 24);
if (found !== undefined) console.log(found, found * 2, primes[99]);
console.log(first([primes, []]));
console.log(mix(mix(0, 1), 2));
console.log(roll(1));
