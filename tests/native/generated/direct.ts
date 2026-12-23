// Only called, so these are plain Rust functions.
function gcd(a: number, b: number): number {
  return b === 0 ? a : gcd(b, a % b);
}
function isShort(text: string): boolean {
  return text.length < gcd(12, 18);
}

// Also used as a value, so it has an object as well.
function half(n: number): number {
  return n / 2;
}

console.log(isShort('four'), half(3), [1, 2].map(half));
