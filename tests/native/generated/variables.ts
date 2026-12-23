// Where variables live: plain Rust variables, unboxed ones, counted bindings that closures
// share, and bindings that must check for use before their declaration.

let total = 0;

export function sum(values: number[]) {
  let result = 0;
  for (const value of values) result += value;
  for (let index = 0; index < 3; index++) result -= index;
  return result;
}

export function counter() {
  let count = 0;
  const step = 2;
  return () => (count += step);
}

export function early() {
  const read = () => later;
  const before = read;
  const later = 1;
  return before();
}

total = sum([1, 2, 3]) + counter()() + early();
console.log(total);
