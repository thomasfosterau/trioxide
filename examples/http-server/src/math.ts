// Plain numeric functions: trioxide's Rust backend (the one behind WASM islands) compiles these.

export function fib(n: number): number {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

/** How many primes are at most `n`. */
export function countPrimes(n: number): number {
  let count = 0;
  for (let candidate = 2; candidate <= n; candidate++) {
    if (isPrime(candidate)) count++;
  }
  return count;
}

function isPrime(n: number): boolean {
  for (let divisor = 2; divisor * divisor <= n; divisor++) {
    if (n % divisor === 0) return false;
  }
  return true;
}
