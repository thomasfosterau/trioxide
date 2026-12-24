// Arrays of instances that are only read and assigned by number, and gone through.

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) { this.x = x; this.y = y; }
  sum(): number { return this.x + this.y; }
}

const points: Point[] = [];
for (let i = 0; i < 5; i++) points.push(new Point(i, i * 2));
let total = 0;
for (let i = 0; i < points.length; i++) total += points[i].sum();
for (const point of points) total += point.x;
console.log(total, points.length);

// Reads outside, and `undefined` from them.
console.log(points[9] === undefined, points[-1] === undefined, points[0.5] === undefined);
console.log(points[7]?.x, points[1]?.x);
try { console.log(points[7].x); } catch (error) { console.log((error as Error).message); }
try { points[7].x = 1; } catch (error) { console.log((error as Error).message); }
try { points[7].sum(); } catch (error) { console.log((error as Error).message); }

// Results and order of evaluation.
const log: string[] = [];
function noted(name: string, value: number): number { log.push(name); return value; }
function made(name: string, x: number): Point { log.push(name); return new Point(x, 0); }
function all(name: string): Point[] { log.push(name); return points; }
console.log(all("a").push(made("b", 1), made("c", 2)), log.join());
all("d")[noted("e", 0)] = made("f", 40);
console.log(points[0].x, log.join());
console.log(points.push(), points.pop()!.x, points.shift()!.x, points.length);

// Holes.
class Slots {
  slots: Point[] = [];
  put(index: number, point: Point): void { this.slots[index] = point; }
  count(): number {
    let count = 0;
    for (const slot of this.slots) if (slot) count++; else count += 100;
    return count;
  }
}
const slots = new Slots();
slots.put(3, new Point(1, 1));
slots.put(1, new Point(2, 2));
console.log(slots.count(), slots.slots.length, slots.slots[0] === undefined, slots.slots[1].x);
slots.put(-1, new Point(5, 5));
slots.put(-0, new Point(6, 6));
console.log(slots.count(), slots.slots[-1].x, slots.slots[0].x);
const wide = new Slots();
wide.put(1e6, new Point(3, 3));
console.log(wide.slots.length, wide.slots[1e6].x, wide.slots.pop()!.x, wide.slots.length);

// Elements that change while a loop goes through them, and leaving it.
const growing = [new Point(1, 0)];
for (const point of growing) if (growing.length < 6) growing.push(new Point(point.x + 1, 0));
console.log(growing.length, growing[5].x);
function find(points: Point[], x: number): Point | undefined {
  for (const point of points) if (point.x === x) return point;
  return undefined;
}
console.log(find(growing, 3)?.x, find(growing, 30) === undefined);
outer: for (const a of growing) {
  for (const b of growing) {
    if (b.x > 2) continue outer;
    if (a.x > 3) break outer;
    total += a.x * b.x;
  }
}
console.log(total);

// Closures over each element.
const callbacks: (() => number)[] = [];
for (const point of growing) callbacks.push(() => point.x);
growing[1].x = 100;
console.log(callbacks.map((callback) => callback()).join());

// Assigned loop variables.
for (let point of growing) { point = new Point(point.x + 1, 1); total += point.sum(); }
console.log(total);

// Lists that can be missing.
class Node {
  name: string;
  children: Node[] | null = null;
  parent: Node | null = null;
  constructor(name: string) { this.name = name; }
  add(child: Node): Node {
    this.children ??= [];
    this.children.push(child);
    child.parent = this;
    return this;
  }
}
const root = new Node("root").add(new Node("a").add(new Node("b"))).add(new Node("c"));
function names(node: Node): string {
  let out = node.name;
  if (node.children) for (const child of node.children) out += "(" + names(child) + ")";
  return out;
}
console.log(names(root), root.children?.length, root.children![1].children?.length);
try { for (const child of root.children![1].children!) names(child); } catch (error) { console.log((error as Error).message); }
try { root.children![1].children![2] = root; } catch (error) { console.log((error as Error).message); }
try { root.children![1].children!.push(root); } catch (error) { console.log((error as Error).message); }

// Lists of lists.
const grid: Point[][] = [];
for (let y = 0; y < 3; y++) {
  const row: Point[] = [];
  for (let x = 0; x < 3; x++) row.push(new Point(x, y));
  grid.push(row);
}
let diagonal = 0;
for (let i = 0; i < grid.length; i++) diagonal += grid[i][i].sum();
for (const row of grid) for (const point of row) diagonal += point.x;
console.log(diagonal, grid[0] === grid[0], grid[0] === grid[1]);

// Literals that end up in one place.
const either = total > 0 ? [new Point(1, 2)] : [new Point(3, 4), new Point(5, 6)];
let chosen = either;
if (total < 0) chosen = [];
console.log(chosen.length, chosen[0].y);

// A queue.
const queue = [root];
let order = "";
while (queue.length > 0) {
  const node = queue.shift()!;
  order += node.name;
  if (node.children) for (const child of node.children) queue.push(child);
}
console.log(order);

// Suspended in a loop.
export async function main(): Promise<void> {
  let sum = 0;
  for (const point of growing) { await null; sum += point.x; if (point.x > 100) return; }
  console.log(sum);
}

// Each of these needs a real array.
class Seen { v = 1; }
const seen = [new Seen(), new Seen()];
console.log(seen.map((it) => it.v).join(), Array.isArray(seen));
class Cut { v = 1; }
const cut = [new Cut(), new Cut()];
cut.length = 1;
console.log(cut.length, cut[1]);
class Mixed { v = 1; }
const mixed: (Mixed | number)[] = [new Mixed(), 2];
console.log(mixed.length, mixed[1]);
class Keyed { v = 1; }
const keyed = [new Keyed()];
for (const key in keyed) console.log(key, keyed[key].v);
class Gone { v = 1; }
const gone = [new Gone()];
console.log(delete gone[0], gone.length, 0 in gone);

// Cycles through lists are freed.
for (let i = 0; i < 1000; i++) new Node("x").add(new Node("y"));
