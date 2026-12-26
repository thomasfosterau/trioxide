// TypeScript would say that these are numbers, but nobody declared that.
export function plus(left = 1, right = left) {
  let sum = 0;
  sum = left + right;
  return sum + sum;
}
