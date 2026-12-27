// Reads of elements that an array of unknown type doesn't have.
const unknown = (value: unknown): any => value;

class Stack extends Array<number> {}

function memoised(compute: (index: number) => number): (index: any) => number {
  const cache = unknown([]);
  return (index) => (cache[index] ??= compute(index));
}

export function main(): void {
  let computed = 0;
  const square = memoised((index) => (computed++, index * index));
  let sum = 0;
  for (let round = 0; round < 3; round++) {
    for (const index of [4, 0, 2, 9, "2", 40]) sum += square(index);
  }
  console.log(sum, computed);

  const list = unknown([1, , undefined, null]);
  const seen: unknown[] = [];
  for (let index = 0; index <= list.length; index++) seen.push(list[index], index in list);
  console.log(seen);
  const at = (array: any, index: any): unknown => array[index];
  console.log(at(list, -1), at(list, 1.5), at(list, NaN), at(list, 4294967295), at(list, 1e300), at(list, -0));

  const sparse = unknown([]);
  sparse[5_000_000] = "far";
  console.log(at(sparse, 0), at(sparse, 5_000_000), at(sparse, 5_000_001));

  const guarded = unknown([]);
  Object.defineProperty(guarded, 1, { get: () => "from a getter" });
  console.log(at(guarded, 0), at(guarded, 1), at(guarded, 2));

  const frozen = unknown(Object.freeze(["a"]));
  console.log(at(frozen, 0), at(frozen, 1));

  const named = unknown(["b"]);
  named[-1] = "minus one";
  named[1.5] = "between";
  console.log(at(named, -1), at(named, 1.5), at(named, 1));

  const stack = unknown(new Stack(2));
  console.log(at(stack, 0), at(stack, 2));

  // Prototypes with elements, of one array only.
  const heir = unknown([]);
  Object.setPrototypeOf(heir, { 0: "inherited", __proto__: Array.prototype });
  console.log(at(heir, 0), at(heir, 1), at([], 0));
  const second = unknown([]);
  Object.setPrototypeOf(second, ["parent"]);
  console.log(at(second, 0), at(second, 1));
  const proxied = unknown([]);
  Object.setPrototypeOf(proxied, new Proxy({}, { get: (_, key) => `asked for ${String(key)}` }));
  console.log(at(proxied, 7));
  const orphan = unknown(["only"]);
  Object.setPrototypeOf(orphan, null);
  console.log(at(orphan, 0), at(orphan, 1));

  const holes = unknown([1, , 3]);
  console.log(
    holes.map((value: unknown) => value === undefined),
    holes.reduce((total: number, value: number) => total + value, 0),
    holes.filter(() => true).length,
    holes.find((value: unknown) => value === undefined),
    holes.some((value: unknown) => value === undefined),
  );
  const shrinking = unknown([1, 2, 3, 4]);
  const visited: unknown[] = [];
  shrinking.forEach((value: unknown) => (visited.push(value), (shrinking.length = 2)));
  console.log(visited);
}
