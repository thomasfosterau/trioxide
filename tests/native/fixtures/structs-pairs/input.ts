// Arrays of a few elements that the program only reads by their indexes, and others like them
// that it uses as lists.
const DIRECTIONS: [number, number][] = [[0, 1], [1, 0], [0, -1], [-1, 0]];

const extremes = (all: number[]): [number, number] => {
  let [low, high] = [Infinity, -Infinity];
  for (const it of all) {
    if (it < low) low = it;
    if (it > high) high = it;
  }
  return [low, high];
};

function split(text: string): [string, string] | undefined {
  const at = text.indexOf("=");
  if (at < 0) return undefined;
  return [text.slice(0, at), text.slice(at + 1)];
}

function reached(size: number): number {
  const seen: boolean[] = new Array(size * size).fill(false);
  const queue: [number, number][] = [[0, 0]];
  let count = 0;
  while (queue.length > 0) {
    const [x, y] = queue.pop()!;
    if (seen[y * size + x]) continue;
    seen[y * size + x] = true;
    count++;
    for (const [dx, dy] of DIRECTIONS) {
      const [a, b] = [x + dx, y + dy];
      if (a >= 0 && b >= 0 && a < size && b < size) queue.push([a, b]);
    }
  }
  return count;
}

const flags = (value: number): [boolean, boolean] => [value > 1, value > 2];
const sameLength = (value: number): [number, number, number] => [value, value * 2, value * 3];

// Used as lists, or changed.
const measured = (value: number): number[] => [value, value + 1];
const walked = (value: number): number[] => [value, value + 2];
const spread = (value: number): number[] => [value, value + 3];
const changed = (value: number): [number, number] => [value, value + 4];
const longer = (value: number, more: boolean): number[] => (more ? [value, 1, 2] : [value, 1]);
const written = (value: number): [number, number] => [value, value + 5];
const compared = (value: number): [number, number] => [value, value + 6];
const beyond = (value: number): number[] => [value, value + 7];
const rest = (value: number): number[] => [value, value + 8];
const looped = (value: number): number[] => [value, value + 9];

export function main() {
  const [low, high] = extremes([3, 1, 2]);
  const one = extremes([5]);
  console.log(low, high, one[0], one[1]);
  const parts = split("a=b=c");
  console.log(parts?.[0], parts?.[1], split("none")?.[1], split("x") === undefined);
  const [name = "nobody", value] = split("k=v") ?? ["d", "e"];
  console.log(name, value, reached(7));
  const [first, second] = flags(2);
  console.log(first, second, sameLength(4)[2]! + sameLength(1)[0]!);
  const pairs = [1, 2, 3].map((it): [number, number] => [it, it * it]);
  console.log(pairs.map(([a, b]) => a + b).join(), pairs.filter((it) => it[1] > 3).length);
  const points = new Map<string, [number, number]>([["p", [1, 2]]]);
  points.set("q", [3, 4]);
  console.log(points.get("q")![1], points.get("r")?.[0]);

  const all = measured(1);
  console.log(all[0], all.length);
  let sum = 0;
  for (const it of walked(1)) sum += it;
  const them = walked(5);
  console.log(sum, them[1], [...spread(1), spread(2)[0]].join());
  const it = changed(1);
  const same = it;
  it[0] = 9;
  console.log(same[0], same[1]);
  console.log(longer(1, true)[2], longer(1, false)[2]);
  console.log(JSON.stringify(written(1)), written(2)[1]);
  const pair = compared(1);
  const others = [pair, compared(1)];
  console.log(others[0] === pair, others[1] === pair, pair[1]);
  console.log(beyond(1)[0], beyond(1)[2]);
  const [head, ...tail] = rest(1);
  console.log(head, tail.length, tail[0]);
  const items = looped(1);
  let total = items[0]!;
  for (let i = 0; i < 2; i++) total += items[i]!;
  console.log(total);
}
