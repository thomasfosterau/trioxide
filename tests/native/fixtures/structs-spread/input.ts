// Spread, `concat`, `splice` and `unshift` of arrays that are lists.
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

const show = (list: number[]) => `${list.length}:${list.join()}`;
const points = (list: Point[]) => {
  let text = "";
  for (const point of list) text += point ? `(${point.x} ${point.y})` : "-";
  return text;
};

function spreads() {
  const a = [1, 2, 3];
  const b = [4, 5];
  const copy = [...a];
  copy.push(9);
  const all = [0, ...a, ...b, 6, ...copy];
  let grown = [7];
  for (let i = 0; i < 3; i++) grown = [...grown, i, ...grown];
  const change = () => {
    a.push(100);
    return a.length;
  };
  // The elements are read before what follows.
  const order = [...a, change(), ...a];
  return [show(copy), show(all), show(grown), show(order), show([...a, ...[], ...b])];
}

function pushes() {
  const a = [1, 2];
  const lengths = [a.push(...a, 3, ...a), a.push(...[]), a.unshift(), a.unshift(8, ...a, 9)];
  a.push(...[5].concat(a.slice(0, 2)));
  return [show(a), show(lengths)];
}

function maths() {
  const a = [3, -1, 7];
  const none: number[] = [];
  const holes = new Array(2);
  holes[1] = 4;
  return [
    Math.max(...a), Math.min(...a), Math.hypot(...a), Math.max(...none), Math.min(...none),
    Math.max(...holes), Math.max(0, ...a),
  ];
}

function concats() {
  const a = [1, 2];
  const b = [3];
  const change = () => {
    a.push(50);
    return 4;
  };
  const all = a.concat(b, change(), a);
  const nothing = a.concat();
  nothing[0] = -1;
  return [show(all), show(nothing), show(a), show(b.concat([], [6, 7], 8))];
}

function splices(a: number[]) {
  const log: string[] = [];
  const run = (start: number, count: number) => {
    const list = [...a];
    log.push(show(list.splice(start, count)) + " " + show(list));
    const more = [...a];
    log.push(show(more.splice(start, count, 77)) + " " + show(more));
    const most = [...a];
    log.push(show(most.splice(start, count, 77, ...a, 78)) + " " + show(most));
  };
  for (const start of [0, 2, -1, -99, 99, NaN, 1.9]) {
    for (const count of [0, 1, 2.7, 99, -1, NaN, Infinity]) run(start, count);
  }
  const rest = [...a];
  log.push(show(rest.splice(2)) + " " + show(rest));
  return log.join("\n");
}

// Holes stay holes, except in a spread.
function holes() {
  const a = [1, 2, 3];
  a[6] = 7;
  const spread = [...a];
  const joined = a.concat(a, 5);
  const start = a.length;
  a.splice(1, 1);
  const taken = a.splice(2, 2, 40, 41, 42);
  a.unshift(-1);
  const has = (list: number[]) => {
    let text = "";
    for (let i = 0; i < list.length; i++) text += i in list ? list[i] : "_";
    return text;
  };
  const far = [1];
  far[100000] = 2;
  const removed = far.splice(1, 99998, 5);
  far.unshift(6, 7);
  return [
    has(spread), has(joined), start, has(a), has(taken), removed.length, far.length, far[2], far[3],
    far[far.length - 1], far[4],
  ];
}

function instances() {
  const a = [new Point(1, 2), new Point(3, 4)];
  const b = [...a, new Point(5, 6)];
  b[0].x = 10;
  const c = a.concat(b, new Point(7, 8));
  const taken = c.splice(1, 2, new Point(9, 9), ...a);
  c.unshift(taken[0]);
  const grid = [[1, 2], [3]];
  const more = [...grid, [4, 5]];
  more[0].push(6);
  const flat = grid[0].concat(grid[1], more[2]);
  return [points(a), points(b), points(c), points(taken), show(flat), more.length];
}

// Lists that could be missing.
function missing(rows: number[][]) {
  const errors: string[] = [];
  const attempt = (index: number) => {
    const list = [1];
    try {
      list.push(...rows[index]);
      list.push(Math.max(...rows[index]));
    } catch (error) {
      errors.push((error as Error).message);
    }
    try {
      list.push(Math.min(...rows[index]));
    } catch (error) {
      errors.push((error as Error).message);
    }
    try {
      list.push([...rows[index]].length);
    } catch (error) {
      errors.push((error as Error).message);
    }
    return show(list.concat(rows[index], rows[0]));
  };
  return [attempt(0), attempt(1), attempt(2), errors.join("\n")];
}

// Removing from and adding to both ends and the middle.
function queue(n: number) {
  const list: Point[] = [];
  let total = 0;
  for (let i = 0; i < n; i++) {
    list.splice(i % (list.length + 1), 0, new Point(i, -i));
    if (i % 3 === 2) total += list.splice(i % list.length, 1)[0].x;
  }
  return [total, list.length, points(list.slice(0, 4))];
}

// These have other elements or other uses, so they stay objects.
function others() {
  const text = [..."abc"];
  const set = [...new Set([1, 1, 2])];
  const mixed = [...set, "x"];
  const joined = set.concat([4], [[5]] as never);
  const kept = [1, 2];
  const seen = [kept, ...text];
  const removed = kept.splice(0, 1);
  let maybe: number[] | undefined = [1];
  if (text.length > 2) maybe = undefined;
  let error = "";
  try {
    console.log([...maybe!]);
  } catch (caught) {
    error = (caught as Error).message;
  }
  return [text, set, mixed, joined, seen, removed, error];
}

export function main() {
  console.log(spreads());
  console.log(pushes());
  console.log(maths());
  console.log(concats());
  console.log(splices([1, 2, 3, 4, 5]));
  console.log(splices([]));
  console.log(holes());
  console.log(instances());
  console.log(missing([[5, 6], [7]]));
  console.log(queue(50));
  console.log(others());
}
