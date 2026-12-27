// Lists that code which doesn't know their type freezes, or gives elements of other types.

interface Point {
  x: number;
  y: number;
}

const store = new Map<string, (value: any) => any>([
  ["freeze", (value) => Object.freeze(value)],
  ["seal", (value) => Object.seal(value)],
  ["close", (value) => Object.preventExtensions(value)],
  ["text", (value) => value.push("text")],
  ["nothing", (value) => value.unshift(null, undefined)],
  ["first", (value) => (value[0] = { other: true })],
  [
    "getter",
    (value) => Object.defineProperty(value, 1, { get: () => "got", configurable: true, enumerable: true }),
  ],
]);

function attempt(action: () => unknown): unknown {
  try {
    return action();
  } catch (error) {
    return (error as Error).constructor.name;
  }
}

export function main() {
  const lines: unknown[] = [];
  for (const [name, change] of store) {
    const points: Point[] = [
      { x: 1, y: 2 },
      { x: 3, y: 4 },
    ];
    const numbers = [1, 2, 3];
    let total = 0;
    for (const it of points) total += it.x * it.y;
    for (const it of numbers) total += it;
    change(points);
    change(numbers);
    lines.push(name, total, points, numbers, Object.isFrozen(points), Object.isSealed(numbers));
    lines.push(attempt(() => points.push({ x: 5, y: 6 })));
    lines.push(attempt(() => (numbers[0] = 9)));
    lines.push(attempt(() => numbers.pop()));
    lines.push(points.length, numbers.length, JSON.stringify([points, numbers]));
  }
  return lines;
}
