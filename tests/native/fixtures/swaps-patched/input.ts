/** Swaps go through the iterator of arrays, which this changes. */
export function main(): void {
  const original = Array.prototype[Symbol.iterator];
  let count = 0;
  Array.prototype[Symbol.iterator] = function (this: unknown[]) {
    count++;
    return original.call(this);
  } as typeof original;
  let first = 1;
  let second = 2;
  [first, second] = [second, first];
  Array.prototype[Symbol.iterator] = original;
  console.log(first, second, count);
}
