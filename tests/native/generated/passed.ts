function times(count: number, run: (index: number) => number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) sum += run(i);
  return sum;
}

// Passes itself a closure of its own, so there is no end to the types of those.
function nested(depth: number, run: (depth: number) => number): number {
  return depth === 0 ? run(0) : 1 + nested(depth - 1, (inner) => run(depth) + inner);
}

let calls = 0;
console.log(times(3, (index) => index * 2), times(4, (index) => (calls += index)));
console.log(nested(3, (depth) => depth + calls), nested(2, () => calls));
